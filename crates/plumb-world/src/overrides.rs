//! The world one test runs in: the `[world]` table with the overrides
//! whose `tests` glob matches the test's name applied in order. A later
//! value wins field by field, `fixtures` merge by name, and `pass_through`
//! and `polls` replace the list.

use plumb_protocol::world::World;

/// The world `test` runs in. `overrides` is cleared in the result.
pub fn for_test(world: &World, test: &str) -> World {
    let _ = test;
    world.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use plumb_protocol::world::{
        ClockDecl, ClockMode, Device, Fixture, FixtureResponse, RequestMatch, Viewport,
        WorldOverride,
    };
    use std::collections::BTreeMap;

    fn fixture(url: &str, status: u16) -> Fixture {
        Fixture {
            matches: RequestMatch {
                method: None,
                url: url.into(),
            },
            response: FixtureResponse {
                status: Some(status),
                ..Default::default()
            },
        }
    }

    fn world() -> World {
        World {
            pass_through: Some(vec!["localhost:*".into()]),
            fixtures: Some(BTreeMap::from([
                ("a".into(), fixture("https://a.test/*", 200)),
                ("b".into(), fixture("https://b.test/*", 200)),
            ])),
            device: Some(Device {
                locale: Some("en-GB".into()),
                timezone: Some("UTC".into()),
                viewport: None,
            }),
            seed: Some(1),
            overrides: Some(vec![
                WorldOverride {
                    tests: "npm:@plumb/e2e::network *".into(),
                    pass_through: Some(vec![]),
                    fixtures: Some(BTreeMap::from([(
                        "b".into(),
                        fixture("https://b.test/*", 500),
                    )])),
                    device: Some(Device {
                        locale: None,
                        timezone: Some("Europe/London".into()),
                        viewport: Some(Viewport {
                            width: 390,
                            height: 844,
                            device_pixel_ratio: None,
                        }),
                    }),
                    ..Default::default()
                },
                WorldOverride {
                    tests: "*failed*".into(),
                    seed: Some(7),
                    clock: Some(ClockDecl {
                        mode: Some(ClockMode::Real),
                        start: None,
                    }),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        }
    }

    #[test]
    fn a_test_no_override_names_gets_the_table() {
        let w = for_test(&world(), "npm:@plumb/e2e::runs list");
        assert_eq!(w.overrides, None);
        assert_eq!(w.pass_through, world().pass_through);
        assert_eq!(w.seed, Some(1));
    }

    #[test]
    fn overrides_apply_in_order_field_by_field() {
        let w = for_test(
            &world(),
            "npm:@plumb/e2e::network log shows a failed request",
        );
        assert_eq!(w.pass_through, Some(vec![]));
        let fixtures = w.fixtures.unwrap();
        assert_eq!(fixtures["a"].response.status, Some(200));
        assert_eq!(fixtures["b"].response.status, Some(500));
        let device = w.device.unwrap();
        assert_eq!(device.locale.as_deref(), Some("en-GB"));
        assert_eq!(device.timezone.as_deref(), Some("Europe/London"));
        assert_eq!(device.viewport.unwrap().width, 390);
        assert_eq!(w.seed, Some(7));
        assert_eq!(w.clock.unwrap().mode, Some(ClockMode::Real));
        assert_eq!(w.overrides, None);
    }

    #[test]
    fn a_later_clock_start_keeps_an_earlier_mode() {
        let mut table = world();
        table.clock = Some(ClockDecl {
            mode: Some(ClockMode::Virtual),
            start: Some("2026-01-01T00:00:00Z".into()),
        });
        table.overrides = Some(vec![WorldOverride {
            tests: "*".into(),
            clock: Some(ClockDecl {
                mode: None,
                start: Some("2027-01-01T00:00:00Z".into()),
            }),
            ..Default::default()
        }]);
        let clock = for_test(&table, "t").clock.unwrap();
        assert_eq!(clock.mode, Some(ClockMode::Virtual));
        assert_eq!(clock.start.as_deref(), Some("2027-01-01T00:00:00Z"));
    }
}
