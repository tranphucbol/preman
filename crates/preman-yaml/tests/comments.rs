use preman_yaml::edit::set_keyed_values;

#[test]
fn given_a_comment_after_a_double_quoted_value_when_edited_then_the_comment_stays() {
    let text = "values:\n  - key: a\n    value: \"say \\\"hi\\\" # not a comment\" # kept\n  - key: b\n    value: \"2\"\n";
    let edited = set_keyed_values(text, "values", &[("a".into(), "bye".into())]).unwrap();
    assert_eq!(
        edited,
        "values:\n  - key: a\n    value: \"bye\" # kept\n  - key: b\n    value: \"2\"\n"
    );
}
