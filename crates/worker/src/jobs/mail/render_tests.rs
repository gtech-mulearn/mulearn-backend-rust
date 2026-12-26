//! Tests for [`render`]. Every expected output and every error class here was computed once by real Django 4.2.7
//! (Python 3.10, a locmem `Engine` with autoescape on, `LANGUAGE_CODE` "en-us", `USE_TZ`) from the same templates
//! and the same context, then pasted as literals; the tests that Django does not back say so.

use proptest::prelude::*;
use serde_json::json;

use super::*;

/// The context every test renders with.
fn context() -> Map<String, Value> {
    let Value::Object(map) = json!({
        "user": {"full_name": "it's o'neil 2nd", "email": "a@b.c", "role": "", "role_title": "lead",
                 "purpose": "delete", "ids": [10, 20], "amp": "a & b <c> \"d\" 'e'"},
        "base_url": "https://x.org/?a=1&b=2", "zero": 0, "one": 1, "onef": 1.0, "half": 0.5, "t": true, "f": false,
        "none": null, "s": "abc", "list": [1, 2.0], "list3": [1, 2, 3], "obj": {"k": 1, "0": "zero"},
        "o1": {"a": 1, "b": [2]}, "o2": {"b": [2.0], "a": true}, "o3": {"a": 1, "b": [2], "c": 3}
    }) else {
        unreachable!("an object literal")
    };
    map
}

/// Renders template `t` among `templates`.
fn run(templates: &[(&str, &'static str)]) -> Result<String, RenderError> {
    render(&|wanted: &str| templates.iter().find(|(name, _)| *name == wanted).map(|(_, src)| *src), "t", &context())
}

/// Checks that each template, alone, renders as Django rendered it.
fn check(cases: &[(&'static str, &str)]) {
    for &(src, want) in cases {
        assert_eq!(run(&[("t", src)]).as_deref(), Ok(want), "{src:?}");
    }
}

/// Checks that each `{% if <condition> %}` takes its branch exactly when Django's did.
fn check_if(cases: &[(&str, bool)]) {
    for &(cond, want) in cases {
        let src = format!("{{% if {cond} %}}y{{% else %}}n{{% endif %}}").leak();
        assert_eq!(run(&[("t", src)]).as_deref(), Ok(if want { "y" } else { "n" }), "{cond:?}");
    }
}

#[test]
fn text_and_comments() {
    check(&[
        ("a {# note #} b", "a  b"),
        ("{# {{ x }} {% if %} #}x", "x"),
        // A tag ends on its own line, or is text.
        ("a{#\n#}b", "a{#\n#}b"),
        ("a{{\n x }}b{%\n if %}c", "a{{\n x }}b{%\n if %}c"),
        ("a { b } {x}} %} #} }}", "a { b } {x}} %} #} }}"),
        // White space around tags is kept as is.
        ("  {% if t %}\n  x\n{% endif %}\n", "  \n  x\n\n"),
    ]);
}

#[test]
fn variables_dotted_lookups_and_literals() {
    check(&[
        ("{{ user.email }} {{ user.ids.1 }} {{ s.0 }} {{ obj.0 }} {{ user.ids.01 }}", "a@b.c 20 a zero 20"),
        (
            "{{ none }} {{ t }} {{ onef }} {{ list }} {{ obj }}",
            "None True 1.0 [1, 2.0] {&#x27;k&#x27;: 1, &#x27;0&#x27;: &#x27;zero&#x27;}",
        ),
        ("{{ 5 }}{{ -5 }}{{ +5 }}{{ 1_000 }}{{ 01 }} {{ True }} {{ None }}", "5-5510001 True None"),
        ("{{ 'a\\'b' }} {{ \"c\\\"d\" }} {{ 'e\\\\f' }}", "a'b c\"d e\\f"),
        ("{{ user.role_title | upper }}", "LEAD"),
        ("{{ s.0.0 }}{{ s.0.1 }}|{{ half }}|{{ True.x }}|{{ user.ids.1.x }}", "a|0.5||"),
    ]);
}

#[test]
fn missing_variables_are_empty() {
    check(&[("[{{ missing }}|{{ user.missing }}|{{ user.ids.5 }}|{{ s.x }}|{{ one.x }}]", "[||||]")]);
}

#[test]
fn autoescape() {
    check(&[
        ("{{ base_url }}", "https://x.org/?a=1&amp;b=2"),
        ("{{ user.amp }}", "a &amp; b &lt;c&gt; &quot;d&quot; &#x27;e&#x27;"),
        ("{{ '<b>'|default:'x' }}", "<b>"),
        // String literals are safe; `title` keeps the mark, `upper` drops it, `default` returns its argument's.
        (
            "{{ '<b>' }} {{ '<b>'|upper }} {{ '<b>'|title }} {{ missing|default:'<i>' }} {{ user.amp|title }}",
            "<b> &lt;B&gt; <B> <i> A &amp; B &lt;C&gt; &quot;D&quot; &#x27;E&#x27;",
        ),
    ]);
}

#[test]
fn title_filter() {
    check(&[
        ("{{ user.full_name|title }}", "It&#x27;s O&#x27;Neil 2nd"),
        ("{{ 'hello wORLD 2nd 3RD a1b x_y'|title }}", "Hello World 2nd 3rd A1b X_Y"),
        ("{{ none|title }} {{ onef|title }} {{ list|title }}", "None 1.0 [1, 2.0]"),
    ]);
}

#[test]
fn upper_filter() {
    check(&[(
        "{{ user.role_title|upper }} {{ 'straße ﬁ'|upper }} {{ t|upper }} {{ missing|upper }}",
        "LEAD STRASSE FI TRUE ",
    )]);
}

#[test]
fn default_filter_with_literal_and_variable_arguments() {
    check(&[
        ("{{ user.role|default:'none' }} {{ user.role|default:user.email }}", "none a@b.c"),
        ("{{ zero|default:5 }} {{ one|default:5 }}", "5 1"),
        ("{{ missing|default:True }} {{ none|default:list }}", "True [1, 2.0]"),
        ("{{ f|default:'' }}|{{ s|default:'x' }}", "|abc"),
    ]);
}

/// Django's `date` answers "" for anything but a date or a datetime, and no JSON value is either.
#[test]
fn date_filter_answers_empty() {
    check(&[(
        "[{{ now|date:'Y' }}{{ s|date }}{{ one|date:'D' }}{{ list|date:\"Y-m-d\" }}{{ none|date:'Y' }}{{ obj|date }}]",
        "[]",
    )]);
}

#[test]
fn chained_filters() {
    check(&[
        ("{{ user.role|default:user.full_name|title|upper }}", "IT&#x27;S O&#x27;NEIL 2ND"),
        ("{{ missing|default:s|upper|title }}", "Abc"),
    ]);
}

#[test]
fn if_elif_else() {
    check(&[
        ("{% if user.role %}A{% elif user.purpose == 'delete' %}B{% else %}C{% endif %}", "B"),
        ("{% if user.role %}A{% elif user.purpose == \"x\" %}B{% else %}C{% endif %}", "C"),
        ("{% if t %}A{% endif %}{% if f %}B{% endif %}{% if none %}C{% else %}D{% endif %}", "AD"),
        ("{% if f %}{% if t %}1{% endif %}{% elif t %}{% if f %}2{% else %}3{% endif %}{% endif %}", "3"),
    ]);
}

#[test]
fn each_operator() {
    check_if(&[("f or t", true), ("f or f", false), ("t and f", false), ("t and t", true), ("not f", true)]);
    check_if(&[("not s", false), ("one == 1", true), ("one != 1", false), ("s != 'abc'", false), ("s != \"x\"", true)]);
}

#[test]
fn precedence_or_and_not_equality() {
    check_if(&[("t or f and f", true), ("not f and f", false), ("not zero == one", true), ("one == not f", true)]);
    check_if(&[("f and f or t", true), ("not not t", true), ("f == f == t", true), ("f and f == f", false)]);
    check_if(&[("not s == 'x'", true)]);
}

#[test]
fn python_equality_and_truthiness() {
    check_if(&[
        ("one == onef", true),
        ("'1' == one", false),
        ("t == one", true),
        ("zero == f", true),
        ("o1 == o2", true),
    ]);
    check_if(&[("missing == None", true), ("list == list", true), ("obj == o1", false), ("user.ids.0 == 10", true)]);
    check_if(&[("none == ''", false), ("half == half", true), ("half == zero", false), ("half == one", false)]);
    check_if(&[("o1 == o3", false), ("o3 == o1", false), ("list == list3", false), ("list3 == list", false)]);
}

/// A missing variable is None and still filtered; a missing filter argument makes its operator false.
#[test]
fn missing_values_in_if() {
    check_if(&[("missing", false), ("missing|upper", true), ("one|default:missing", false)]);
    check_if(&[
        ("not one|default:missing", false),
        ("t or one|default:missing", true),
        ("one|default:missing or t", false),
    ]);
}

#[test]
fn extends_overrides_blocks() {
    let t = "{% extends 'base' %}{% block content %}Hi {{ user.email }}{% endblock %}";
    let base = "<p>{% block content %}default{% endblock %}</p>{% block foot %}F{% endblock foot %}";
    assert_eq!(run(&[("t", t), ("base", base)]).as_deref(), Ok("<p>Hi a@b.c</p>F"));
}

#[test]
fn nested_extends() {
    let t = "{% extends 'm' %}{% block c %}t-c{% endblock %}{% block b %}t-b{% endblock b %}";
    let m = "{% extends 'b' %}{% block a %}m-a {% block c %}m-c{% endblock %}{% endblock %}";
    let b = "[{% block a %}b-a{% endblock %}|{% block b %}b-b{% endblock %}]";
    assert_eq!(run(&[("t", t), ("m", m), ("b", b)]).as_deref(), Ok("[m-a t-c|t-b]"));
}

/// Text and blocks a child has outside its parent's blocks are dropped; a block inside a child's `if` still counts.
#[test]
fn child_content_outside_parent_blocks_is_dropped() {
    let t = "{% extends 'b' %}outside{% block z %}Z{% endblock %}{% if f %}{% block a %}A{% endblock %}{% endif %}";
    assert_eq!(run(&[("t", t), ("b", "<{% block a %}{% endblock %}>")]).as_deref(), Ok("<A>"));
}

/// Django renders a child's text before its `extends` (comments vanish), then the parent.
#[test]
fn text_before_extends_renders() {
    let t = "pre {# c #}{% extends \"b\" %} mid {% block a %}A{% endblock %} post";
    assert_eq!(run(&[("t", t), ("b", "B[{% block a %}x{% endblock %}]")]).as_deref(), Ok("pre B[A]"));
}

/// A mail shaped like μLearn's: an `extends`, a block, `if`/`elif`/`else`, every filter.
#[test]
fn mail_shaped_template() {
    let base = "<html>{% block content %}{% endblock %}<i>{{ base_url }}</i> &copy; {{ now|date:\"Y\" }}</html>\n";
    let want =
        "<html><p>Hi It&#x27;s O&#x27;Neil 2nd,</p>\n<b></b>\n<i>https://x.org/?a=1&amp;b=2</i> &copy; </html>\n";
    assert_eq!(run(&[("t", MAIL), ("base", base)]).as_deref(), Ok(want));
}

/// Django raises `TemplateDoesNotExist` for each: no such template, no such parent, a template extending itself.
#[test]
fn unknown_templates_and_extends_cycles_are_missing() {
    let missing = |name: &str| Err(RenderError::Missing(name.into()));
    assert_eq!(render(&|_: &str| None, "nope", &context()), missing("nope"));
    assert_eq!(run(&[("t", "{% extends 'nope' %}")]), missing("nope"));
    assert_eq!(run(&[("t", "{% extends 't' %}")]), missing("t"));
    assert_eq!(run(&[("t", "{% extends 'u' %}"), ("u", "{% extends 't' %}")]), missing("t"));
}

/// Each is a `TemplateSyntaxError` in Django too: unclosed or stray tags, malformed tags and filters.
#[test]
fn syntax_errors_django_raises() {
    for src in [
        "{% block a %}x",
        "{% if t %}x",
        "{% if t %}x{% else %}y",
        "{% extends 'b' %}{% block a %}",
        "{% extends 't' %}{% block a %}",
        "{% endif %}",
        "{{ }}",
        "{%  %}",
        "{{ user._x }}",
        "{{ s|title:'a' }}",
        "{{ s|default }}",
        "{{ s|default: 'a' }}",
        "{% if t == %}{% endif %}",
        "{% if t f %}{% endif %}",
        "{% if %}{% endif %}",
        "{% block a %}{% endblock %}{% block a %}{% endblock %}",
        "{% block a %}{% block a %}{% endblock %}{% endblock %}",
        "{% block a %}{% endblock b %}",
        "{% block a b %}{% endblock %}",
        "{% if t %}{% else b %}{% endif %}",
        "{% if t %}{% else %}{% elif f %}{% endif %}",
        "{% if t %}{% endif a %}",
        "{{ s }}{% extends 'b' %}",
        "{% extends 'b' %}{% extends 'b' %}",
        "{% extends 'b' 'c' %}",
    ] {
        assert!(matches!(run(&[("t", src), ("b", "")]), Err(RenderError::Syntax(_))), "{src:?}");
    }
}

/// Not backed by Django, which renders all of these: forms beyond the subset are refused, never misrendered.
#[test]
fn forms_beyond_the_subset_are_syntax_errors() {
    let deep = format!("{}{}", "{% if t %}".repeat(LIMIT + 1), "{% endif %}".repeat(LIMIT + 1)).leak();
    let long = format!("{{% if t{} %}}{{% endif %}}", " or t".repeat(LIMIT)).leak();
    for src in [
        "{% for x in list %}{% endfor %}",
        "{{ s|lower }}",
        "{{ s|safe }}",
        "{% if s in list %}{% endif %}",
        "{% if one > 0 %}{% endif %}",
        "{% if t is True %}{% endif %}",
        "{{ 1.5 }}",
        "{{ 1abc }}",
        "{{ user.é }}",
        "{% extends name %}",
        deep,
        long,
    ] {
        assert!(matches!(run(&[("t", src), ("b", "")]), Err(RenderError::Syntax(_))), "{src:?}");
    }
    let deepest = format!("{}y{}", "{% if t %}".repeat(LIMIT), "{% endif %}".repeat(LIMIT)).leak();
    assert_eq!(run(&[("t", deepest)]).as_deref(), Ok("y"));
}

/// Django raises `VariableDoesNotExist` when a filter argument names a missing variable, even after a true value.
#[test]
fn missing_filter_argument_is_a_lookup_error() {
    let Err(RenderError::Lookup(what)) = run(&[("t", "{{ user.email|default:missing }}")]) else {
        panic!("a lookup error")
    };
    assert_eq!(what, "missing in t");
    let t = "{% extends 'b' %}{% block a %}{{ s|default:nope }}{% endblock %}";
    assert_eq!(run(&[("t", t), ("b", "{% block a %}{% endblock %}")]), Err(RenderError::Lookup("nope in t".into())));
}

#[test]
fn syntax_errors_name_the_template_and_the_tag() {
    let Err(RenderError::Syntax(what)) = run(&[("t", "{% extends 'b' %}"), ("b", "x {% now 'Y' %}")]) else {
        panic!("a syntax error")
    };
    assert!(what.starts_with("b: ") && what.contains("now 'Y'"), "{what}");
    let shown = RenderError::Syntax(what).to_string();
    assert!(shown.starts_with("template syntax error: b: "), "{shown}");
}

/// A μLearn-shaped mail, whose every prefix the truncation test renders.
const MAIL: &str = "{% extends \"base\" %}{# body #}\n{% block content %}<p>Hi {{ user.full_name|title }},</p>\n\
    {% if user.purpose == \"delete\" %}<b>{{ user.code }}</b>{% elif user.role %}{{ user.role_title|upper }}\
    {% else %}{{ user.full_name|default:user.email }}{% endif %}\n{% endblock content %}";

/// Every prefix of a mail renders or fails, and never panics.
#[test]
fn truncated_templates_never_panic() {
    for (at, _) in MAIL.char_indices() {
        let _ = run(&[("t", &MAIL[..at]), ("base", &MAIL[at..])]);
    }
}

/// Pieces random templates are made of: every delimiter, tag, operator and filter of the subset, and others.
const PIECES: &[&str] = &[
    "{%",
    "%}",
    "{{",
    "}}",
    "{#",
    "#}",
    "{",
    "}",
    " if ",
    " elif ",
    " else ",
    " endif ",
    " block a ",
    " endblock ",
    " extends 'b' ",
    " extends 't' ",
    " user.ids.1 ",
    " s.0",
    "|title",
    "|upper",
    "|default:",
    "|date:'Y'",
    "'q\\'",
    "\"",
    " == ",
    " != ",
    " not ",
    " and ",
    " or ",
    " in ",
    "\n",
    "1",
    "-",
    "_",
    ".",
    "é",
    " for ",
    "missing",
];

proptest! {
    /// Random templates built from those pieces render or fail, and never panic.
    #[test]
    fn random_templates_never_panic(pieces in prop::collection::vec(prop::sample::select(PIECES), 0..40)) {
        let src: &'static str = pieces.concat().leak();
        let _ = run(&[("t", src), ("b", "{% block a %}{{ s }}{% endblock %}")]);
    }

    /// So do arbitrary strings.
    #[test]
    fn arbitrary_strings_never_panic(src in "\\PC{0,64}") {
        let _ = run(&[("t", src.leak())]);
    }
}
