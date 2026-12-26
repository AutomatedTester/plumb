//! Corrupted components: a Vue or Svelte file is a script and what it shows.

use spul_gaps::corrupt::{can_read, functions_of, Found};

const LINE_VUE: &str = r#"<script setup lang="ts" generic="T extends Array<string>">
import { computed } from 'vue'
const props = defineProps<{ price: number; quantity: number }>()
const label = 'Total'

function left(): number {
  return 99 - props.quantity
}
const total = computed(() => props.price * props.quantity)
</script>

<template>
  <!-- One line of the basket. -->
  <p>£{{ total }}</p>
  <template v-if="left() < 5">Only {{ left() }} more</template>
  <template v-else />
</template>

<style scoped>
p { color: red; }
</style>
"#;

fn found(path: &str, source: &str, lines: &[(usize, usize)]) -> Found {
    functions_of(path, source, lines).expect("it parses")
}

fn names(path: &str, source: &str, lines: &[(usize, usize)]) -> Vec<(String, usize)> {
    let functions = found(path, source, lines).functions;
    functions.into_iter().map(|f| (f.name, f.line)).collect()
}

/// The line of `source` that holds `text`.
fn at(source: &str, text: &str) -> (usize, usize) {
    let line = source.lines().position(|l| l.contains(text)).expect(text) + 1;
    (line, line)
}

#[test]
fn a_function_of_a_vue_components_script_is_corrupted_in_place() {
    let line = at(LINE_VUE, "return 99");
    let found = found("src/Line.vue", LINE_VUE, &[line]);
    assert_eq!(found.outside, None);
    let [left] = &found.functions[..] else {
        panic!("{found:?}");
    };
    assert_eq!(
        (left.name.as_str(), left.line, left.returns),
        ("left", 6, true)
    );
    // Everything around what it returns is as it was.
    let (before, after) = LINE_VUE.split_once("99 - props.quantity").unwrap();
    for text in [&left.corrupted, &left.same] {
        assert!(text.starts_with(before) && text.ends_with(after), "{text}");
        assert_ne!(text, LINE_VUE);
    }
    let line = at(LINE_VUE, "const total");
    assert_eq!(names("Line.vue", LINE_VUE, &[line]), [("total".into(), 9)]);
}

#[test]
fn what_a_vue_component_shows_is_the_components_own() {
    for text in [
        "£{{ total }}",
        "Only {{ left() }}",
        "const label",
        "defineProps",
    ] {
        let line = at(LINE_VUE, text);
        let found = found("src/Line.vue", LINE_VUE, &[line]);
        assert_eq!(found.outside, None, "{text}");
        let [component] = &found.functions[..] else {
            panic!("{text}: {found:?}");
        };
        assert_eq!((component.name.as_str(), component.line), ("Line", line.0));
        assert!(!component.returns && component.silent.is_none());
        // It shows nothing, and is there all the same.
        let (script, _) = LINE_VUE.split_once("<template>").unwrap();
        let (_, style) = LINE_VUE.rsplit_once("</template>").unwrap();
        assert_eq!(
            component.corrupted,
            format!("{script}<template><!-- --></template>{style}")
        );
        // What it shows is as it was.
        let squeezed = |s: &str| s.split_whitespace().collect::<String>();
        assert_ne!(component.same, LINE_VUE);
        assert_eq!(squeezed(&component.same), squeezed(LINE_VUE));
    }
}

#[test]
fn what_went_from_a_template_was_the_components() {
    let (line, _) = at(LINE_VUE, "£{{ total }}");
    let names = names("Line.vue", LINE_VUE, &[(line + 1, line)]);
    assert_eq!(names, [("Line".into(), line)]);
}

#[test]
fn imports_styles_comments_and_blank_lines_do_nothing() {
    for text in ["import {", "color: red", "One line of", "<style", "<script"] {
        let found = found("Line.vue", LINE_VUE, &[at(LINE_VUE, text)]);
        assert_eq!((found.functions.len(), found.outside), (0, None), "{text}");
    }
}

#[test]
fn a_whole_new_component_is_its_functions_and_itself() {
    let all = names("Line.vue", LINE_VUE, &[(1, usize::MAX)]);
    let all: Vec<&str> = all.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(all, ["Line", "left", "total"]);
}

#[test]
fn a_components_other_script_runs_once_and_is_not_its_own() {
    let source = "<script>\nexport const MOST = 99\n</script>\n<script setup>\nconst a = 1\n</script>\n<template><p>{{ a }}</p></template>\n";
    let one = found("A.vue", source, &[(2, 2)]);
    assert_eq!((one.functions.len(), one.outside), (0, Some(2)));
    let both = found("A.vue", source, &[(2, 2), (5, 5)]);
    assert_eq!((both.functions.len(), both.outside), (1, Some(2)));
}

#[test]
fn a_component_with_no_template_to_empty_is_unknown() {
    let no_template = "<script setup lang=\"tsx\">\nconst a = 1\n</script>\n";
    let pug =
        "<script setup>\nconst a = 1\n</script>\n<template lang=\"pug\">\np= a\n</template>\n";
    for source in [no_template, pug] {
        let found = found("A.vue", source, &[(2, 2)]);
        assert_eq!((found.functions.len(), found.outside), (0, Some(2)));
    }
    assert_eq!(found("A.vue", pug, &[(5, 5)]).outside, Some(5));
}

#[test]
fn a_component_that_does_not_parse_is_said_not_to() {
    for source in [
        "<script setup>\nconst = 1\n</script>\n<template><p /></template>\n",
        "<script setup>\nconst a = 1\n",
        "<template><p>\n",
    ] {
        assert_eq!(functions_of("A.vue", source, &[(1, 9)]), None, "{source}");
    }
}

#[test]
fn letters_of_more_than_one_byte_move_nothing() {
    let source = "<template>\n  <p>Café ☕ {{ é() }}</p>\n</template>\r\n<script setup>\r\nfunction é() {\r\n  return 'ü'\r\n}\r\n</script>\r\n";
    let functions = found("A.vue", source, &[(6, 6)]).functions;
    assert_eq!(functions.len(), 1);
    let (before, after) = source.split_once("'ü'").unwrap();
    assert!(functions[0].corrupted.starts_with(before));
    assert!(functions[0].corrupted.ends_with(after));
}

const LINE_SVELTE: &str = r#"<script module>
  let made = 0
</script>

<svelte:options runes={true} />

<script lang="ts">
  let { price, quantity }: { price: number; quantity: number } = $props()
  let total = $derived(price * quantity)
  function left() {
    return 99 - quantity
  }
</script>

{#if left() < 5}
  <p>Only {left()} more</p>
{/if}
<p>£{total}</p>

<style>
  p { color: red; }
</style>
"#;

#[test]
fn a_svelte_component_is_read_too() {
    let path = "src/Line.svelte";
    let line = |text| [at(LINE_SVELTE, text)];
    assert_eq!(
        names(path, LINE_SVELTE, &line("return 99")),
        [("left".into(), 10)]
    );
    for text in ["£{total}", "$derived", "$props", "{#if"] {
        let found = found(path, LINE_SVELTE, &line(text));
        assert_eq!(found.functions.len(), 1, "{text}: {found:?}");
        let component = &found.functions[0];
        assert_eq!(component.name, "Line", "{text}");
        let corrupted = &component.corrupted;
        assert!(corrupted.contains("<svelte:options runes={true} />"));
        assert!(corrupted.contains("return 99") && corrupted.contains("color: red"));
        assert!(!corrupted.contains("{#if") && !corrupted.contains("£{total}"));
    }
    assert_eq!(found(path, LINE_SVELTE, &line("let made")).outside, Some(2));
}

#[test]
fn only_what_can_be_corrupted_is_read() {
    for path in ["a.py", "a.ts", "a.tsx", "a.rb", "a.vue", "b/a.svelte"] {
        assert!(can_read(path), "{path}");
    }
    for path in ["a.rs", "a.d.ts", "a.html", "vue", "a.css"] {
        assert!(!can_read(path), "{path}");
    }
}
