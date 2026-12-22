mod common;

use common::{stepped, store};
use plumb_protocol::{
    protocol::SessionClient,
    timeline::{Event, Origin, RunOutcome, Stream},
    tool::ToolError,
};
use plumb_timeline::{Hash, Query, RunOptions, Store, TimelineReader, TimelineWriter};
use serde_json::{json, Value};

const STREAMS: [Stream; 6] = [
    Stream::Action,
    Stream::Tree,
    Stream::Network,
    Stream::Log,
    Stream::Clock,
    Stream::Frame,
];

fn is_internal(r: Result<impl std::fmt::Debug, ToolError>) -> bool {
    matches!(r, Err(ToolError::Internal(_)))
}

#[test]
fn appends_get_gap_free_sequence_numbers_from_zero() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    assert_eq!(w.run(), "r1");
    for i in 0..5 {
        assert_eq!(w.append(Stream::Log, None, json!({"i": i})).unwrap(), i);
    }
}

#[test]
fn an_event_keeps_the_origin_it_was_appended_with() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    let origin = Origin {
        trace_id: Some("e57fce2c132181f13b920beb08962d01".into()),
        ..Origin::process("service:pricing")
    };
    let body = json!({"kind": "request", "phase": "received", "method": "GET", "path": "/quote"});
    w.append_from(Stream::Service, Some("a1"), Some(&origin), body.clone())
        .unwrap();
    w.append(Stream::Log, None, json!({"text": "hi"})).unwrap();

    let events = store.events("r1", &Query::default()).unwrap();
    assert_eq!(events[0].origin, Some(origin));
    assert_eq!(events[0].cause.as_deref(), Some("a1"));
    assert_eq!(events[0].body, body);
    assert_eq!(events[1].origin, None);
}

#[test]
fn events_read_back_with_run_clock_cause_and_body() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.append(Stream::Action, Some("a1"), json!({"intent": "tap"}))
        .unwrap();
    w.append(Stream::Log, None, json!({"text": "hi"})).unwrap();

    let events = store.events("r1", &Query::default()).unwrap();
    assert_eq!(
        events,
        vec![
            Event {
                seq: 0,
                t: 0,
                stream: Stream::Action,
                run: "r1".into(),
                cause: Some("a1".into()),
                origin: None,
                body: json!({"intent": "tap"}),
            },
            Event {
                seq: 1,
                t: 1_000,
                stream: Stream::Log,
                run: "r1".into(),
                cause: None,
                origin: None,
                body: json!({"text": "hi"}),
            },
        ]
    );
}

#[test]
fn one_hundred_thousand_synthetic_events_write_and_read_back_exactly() {
    let (_d, store) = store();
    let w = store.create_run("big", stepped()).unwrap();
    let mut expected = Vec::with_capacity(100_000);
    for i in 0..100_000u64 {
        let stream = STREAMS[(i % 6) as usize];
        let cause = (i % 3 == 0).then(|| format!("a{}", i / 3));
        let body =
            json!({"i": i, "text": format!("event {i} \u{1F600} \"quoted\"\n"), "n": [i, i * 2]});
        let seq = w.append(stream, cause.as_deref(), body.clone()).unwrap();
        expected.push(Event {
            seq,
            t: i * 1_000,
            stream,
            run: "big".into(),
            cause,
            origin: None,
            body,
        });
    }
    w.finish(RunOutcome::Pass).unwrap();

    // A second handle on the same directory sees exactly what was written.
    let reopened = Store::open(store.root()).unwrap();
    assert_eq!(reopened.events("big", &Query::default()).unwrap(), expected);
}

#[test]
fn queries_filter_by_stream_sequence_and_time() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    for i in 0..12u64 {
        w.append(STREAMS[(i % 6) as usize], None, json!({"i": i}))
            .unwrap();
    }
    let seqs = |q: Query| -> Vec<u64> {
        store
            .events("r1", &q)
            .unwrap()
            .iter()
            .map(|e| e.seq)
            .collect()
    };

    assert_eq!(
        seqs(Query {
            streams: Some(vec![Stream::Tree, Stream::Frame]),
            ..Query::default()
        }),
        vec![1, 5, 7, 11]
    );
    assert_eq!(
        seqs(Query {
            from_seq: Some(3),
            to_seq: Some(5),
            ..Query::default()
        }),
        vec![3, 4, 5]
    );
    // t is seq * 1,000 on the stepped clock; bounds are inclusive.
    assert_eq!(
        seqs(Query {
            from_t: Some(8_000),
            to_t: Some(10_000),
            ..Query::default()
        }),
        vec![8, 9, 10]
    );
    assert_eq!(
        seqs(Query {
            streams: Some(vec![Stream::Action]),
            from_t: Some(1),
            ..Query::default()
        }),
        vec![6]
    );
}

#[test]
fn max_bytes_pages_the_reply_and_says_where_to_continue() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    for i in 0..10u64 {
        w.append(Stream::Log, None, json!({"i": i})).unwrap();
    }
    let all = store.query("r1", &Query::default()).unwrap();
    assert_eq!(all.events.len(), 10);
    assert_eq!(all.next_seq, None);
    let sizes: Vec<u64> = all
        .events
        .iter()
        .map(|e| serde_json::to_vec(e).unwrap().len() as u64)
        .collect();
    assert_eq!(all.bytes, sizes.iter().sum::<u64>());
    let three: u64 = sizes[..3].iter().sum();

    let page = store
        .query(
            "r1",
            &Query {
                max_bytes: Some(three + sizes[3] - 1),
                ..Query::default()
            },
        )
        .unwrap();
    assert_eq!(page.events.len(), 3);
    assert_eq!(page.bytes, three);
    assert_eq!(page.next_seq, Some(3));

    // The first event always comes back, however small the budget.
    let tiny = store
        .query(
            "r1",
            &Query {
                max_bytes: Some(1),
                from_seq: Some(7),
                ..Query::default()
            },
        )
        .unwrap();
    assert_eq!(tiny.events.len(), 1);
    assert_eq!(tiny.events[0].seq, 7);
    assert_eq!(tiny.next_seq, Some(8));
}

#[test]
fn bodies_must_be_json_objects() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    assert!(is_internal(w.append(Stream::Log, None, Value::Null)));
    assert!(is_internal(w.append(Stream::Log, None, json!("text"))));
    // A rejected append does not use up a sequence number.
    assert_eq!(w.append(Stream::Log, None, json!({})).unwrap(), 0);
}

#[test]
fn duplicate_blobs_are_stored_once_across_runs() {
    let (_d, store) = store();
    let a = store.create_run("a", stepped()).unwrap();
    let b = store.create_run("b", stepped()).unwrap();
    let frame = b"\x89PNG not really a png";

    let h1 = a.put_blob(frame).unwrap();
    let h2 = a.put_blob(frame).unwrap();
    let h3 = b.put_blob(frame).unwrap();
    let other = b.put_blob(b"a different frame").unwrap();

    assert_eq!(h1, h2);
    assert_eq!(h1, h3);
    assert_ne!(h1, other);
    assert_eq!(store.blobs().len().unwrap(), 2);
    assert_eq!(store.blob(&h1).unwrap(), frame);
}

#[test]
fn blob_hashes_are_sha256_of_the_bytes() {
    let (_d, store) = store();
    // sha256("test"), as in spec/examples/timeline/Event.frame.json.
    let h = store.blobs().put(b"test").unwrap();
    assert_eq!(
        h,
        Hash("sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".into())
    );
    assert!(store.blobs().contains(&h).unwrap());
    let empty = store.blobs().put(b"").unwrap();
    assert_eq!(store.blob(&empty).unwrap(), Vec::<u8>::new());
}

#[test]
fn malformed_or_missing_blob_hashes_are_tool_errors() {
    let (_d, store) = store();
    assert!(is_internal(
        store.blob(&Hash("sha256:../../etc/passwd".into()))
    ));
    assert!(is_internal(store.blob(&Hash("md5:abc".into()))));
    let absent = Hash(format!("sha256:{}", "0".repeat(64)));
    assert!(!store.blobs().contains(&absent).unwrap());
    assert!(is_internal(store.blob(&absent)));
}

#[test]
fn events_may_refer_to_stored_blobs_only() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    let h = w.put_blob(b"frame").unwrap();
    let seq = w
        .append(
            Stream::Frame,
            Some("a1"),
            json!({"blob": h.0, "media_type": "image/png"}),
        )
        .unwrap();
    let ev = &store.events("r1", &Query::default()).unwrap()[seq as usize];
    assert_eq!(
        store
            .blob(&Hash(ev.body["blob"].as_str().unwrap().into()))
            .unwrap(),
        b"frame"
    );

    let absent = format!("sha256:{}", "1".repeat(64));
    assert!(is_internal(w.append(
        Stream::Frame,
        None,
        json!({"blob": absent})
    )));
    assert!(is_internal(w.append(
        Stream::Frame,
        None,
        json!({"blob": "nope"})
    )));
    // A blob reference carries nothing else but its media type.
    assert!(is_internal(w.append(
        Stream::Frame,
        None,
        json!({"blob": h.0, "extra": 1})
    )));
}

#[test]
fn runs_record_outcome_nondeterminism_and_dependency_hash() {
    let (_d, store) = store();
    let dep = Hash(format!("sha256:{}", "a".repeat(64)));
    let w = store
        .create_run(
            "r1",
            RunOptions {
                dep_hash: Some(dep.clone()),
                ..stepped()
            },
        )
        .unwrap();

    let run = store.run_info("r1").unwrap();
    assert_eq!(run.id, "r1");
    assert_eq!(run.started_at, "2026-12-19T23:00:00Z");
    assert_eq!(run.outcome, RunOutcome::Running);
    assert!(run.nondeterminism.is_empty());
    assert_eq!(run.dep_hash, Some(dep.0.clone()));

    w.declare_nondeterminism("live:plumb-daemon").unwrap();
    w.declare_nondeterminism("live:plumb-daemon").unwrap();
    w.finish(RunOutcome::Fail).unwrap();

    let run = store.run_info("r1").unwrap();
    assert_eq!(run.outcome, RunOutcome::Fail);
    assert_eq!(run.nondeterminism, vec!["live:plumb-daemon".to_string()]);
}

#[test]
fn runs_record_the_test_and_commit_they_checked() {
    let (_d, store) = store();
    let commit = "0123456789abcdef0123456789abcdef01234567";
    let w = store
        .create_run(
            "r1",
            RunOptions {
                test: Some("e2e/suite/runs.test.ts".into()),
                commit: Some(commit.into()),
                ..stepped()
            },
        )
        .unwrap();
    w.finish(RunOutcome::Pass).unwrap();
    let run = store.run_info("r1").unwrap();
    assert_eq!(run.test.as_deref(), Some("e2e/suite/runs.test.ts"));
    assert_eq!(run.commit.as_deref(), Some(commit));

    store.create_run("r2", stepped()).unwrap();
    let run = store.run_info("r2").unwrap();
    assert_eq!((run.test, run.commit), (None, None));
}

#[test]
fn a_run_records_what_drove_its_app() {
    let (_d, store) = store();
    let run = |id: &str, client| {
        let options = RunOptions {
            client,
            ..stepped()
        };
        store.create_run(id, options).unwrap();
        store.run_info(id).unwrap().client
    };
    assert_eq!(
        run("a", Some(SessionClient::None)),
        Some(SessionClient::None)
    );
    assert_eq!(run("b", None), None);
}

#[test]
fn a_commit_must_be_a_full_lowercase_id() {
    let (_d, store) = store();
    for bad in [
        "main",
        "0123abc",
        &"A".repeat(40),
        &"A".repeat(64),
        &"g".repeat(40),
        &"0".repeat(41),
    ] {
        let options = RunOptions {
            commit: Some(bad.to_string()),
            ..stepped()
        };
        assert!(is_internal(store.create_run("r1", options)), "{bad}");
    }
    let options = RunOptions {
        commit: Some("f".repeat(64)),
        ..stepped()
    };
    store.create_run("r1", options).unwrap();
}

#[test]
fn the_wall_clock_is_declared_nondeterministic() {
    let (_d, store) = store();
    let w = store
        .create_run(
            "r1",
            RunOptions {
                started_at: "2026-12-19T23:00:00Z".into(),
                ..RunOptions::default()
            },
        )
        .unwrap();
    w.append(Stream::Log, None, json!({})).unwrap();
    w.append(Stream::Log, None, json!({})).unwrap();
    let ev = store.events("r1", &Query::default()).unwrap();
    assert!(ev[0].t <= ev[1].t);
    assert_eq!(
        store.run_info("r1").unwrap().nondeterminism,
        vec!["wall-clock".to_string()]
    );
}

#[test]
fn a_finished_run_is_closed() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.finish(RunOutcome::Pass).unwrap();
    assert!(is_internal(w.append(Stream::Log, None, json!({}))));
    assert!(is_internal(w.declare_nondeterminism("x")));
    assert!(is_internal(w.finish(RunOutcome::Fail)));
    assert_eq!(store.run_info("r1").unwrap().outcome, RunOutcome::Pass);
}

#[test]
fn running_is_not_an_outcome_to_finish_with() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    assert!(is_internal(w.finish(RunOutcome::Running)));
}

#[test]
fn run_ids_are_unique_and_safe_as_directory_names() {
    let (_d, store) = store();
    store.create_run("r1", stepped()).unwrap();
    assert!(is_internal(store.create_run("r1", stepped())));
    for bad in ["", ".", "..", "../x", "a/b", "a\\b", ".hidden"] {
        assert!(is_internal(store.create_run(bad, stepped())), "{bad:?}");
    }
}

#[test]
fn unknown_runs_are_tool_errors() {
    let (_d, store) = store();
    assert!(is_internal(store.events("nope", &Query::default())));
    assert!(is_internal(store.run_info("nope")));
}

#[test]
fn runs_are_listed_by_id() {
    let (_d, store) = store();
    let b = store.create_run("b", stepped()).unwrap();
    store.create_run("a", stepped()).unwrap();
    b.finish(RunOutcome::ToolError).unwrap();
    let runs = store.runs().unwrap();
    let ids: Vec<_> = runs.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(runs[1].outcome, RunOutcome::ToolError);
}

#[test]
fn a_reader_sees_events_while_the_run_is_still_being_written() {
    let (_d, store) = store();
    let w = store.create_run("live", stepped()).unwrap();
    w.append(Stream::Log, None, json!({"i": 0})).unwrap();
    let reader = Store::open(store.root()).unwrap();
    assert_eq!(reader.events("live", &Query::default()).unwrap().len(), 1);
    w.append(Stream::Log, None, json!({"i": 1})).unwrap();
    assert_eq!(reader.events("live", &Query::default()).unwrap().len(), 2);
    assert_eq!(
        reader.run_info("live").unwrap().outcome,
        RunOutcome::Running
    );
}

#[test]
fn concurrent_appends_keep_the_sequence_gap_free() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                for _ in 0..250 {
                    w.append(Stream::Network, None, json!({})).unwrap();
                }
            });
        }
    });
    let ev = store.events("r1", &Query::default()).unwrap();
    assert_eq!(ev.len(), 1_000);
    for (i, e) in ev.iter().enumerate() {
        assert_eq!(e.seq, i as u64);
    }
    assert!(ev.windows(2).all(|p| p[0].t <= p[1].t));
}

#[test]
fn a_dropped_writer_closes_its_run_as_a_tool_error() {
    let (_d, store) = store();
    let w = store.create_run("r1", stepped()).unwrap();
    w.append(Stream::Log, None, json!({})).unwrap();
    drop(w);
    assert_eq!(store.run_info("r1").unwrap().outcome, RunOutcome::ToolError);

    let w = store.create_run("r2", stepped()).unwrap();
    w.finish(RunOutcome::Pass).unwrap();
    drop(w);
    assert_eq!(store.run_info("r2").unwrap().outcome, RunOutcome::Pass);
}

#[test]
fn a_rejected_run_leaves_its_id_free() {
    let (_d, store) = store();
    let bad = RunOptions {
        dep_hash: Some(Hash("not-a-hash".into())),
        ..stepped()
    };
    assert!(is_internal(store.create_run("r1", bad)));
    store.create_run("r1", stepped()).unwrap();
}

#[test]
fn a_damaged_blob_is_repaired_by_storing_it_again() {
    let (_d, store) = store();
    let h = store.blobs().put(b"frame bytes").unwrap();
    let path = store
        .root()
        .join("blobs/sha256")
        .join(h.0.strip_prefix("sha256:").unwrap());
    std::fs::write(&path, b"").unwrap(); // as a power loss can leave it
    assert_eq!(store.blobs().put(b"frame bytes").unwrap(), h);
    assert_eq!(store.blob(&h).unwrap(), b"frame bytes");
}

#[test]
fn one_unreadable_run_does_not_hide_the_others() {
    let (_d, store) = store();
    store.create_run("a", stepped()).unwrap();
    store.create_run("b", stepped()).unwrap();
    std::fs::write(store.root().join("runs/a/run.json"), b"{trunc").unwrap();
    let ids: Vec<_> = store.runs().unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, ["b"]);
    assert!(is_internal(store.run_info("a")));
}
