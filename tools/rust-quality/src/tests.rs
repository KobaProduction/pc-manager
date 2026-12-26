use super::Report;

fn inspect(source: &str) -> Report {
    let mut report = Report::default();
    report.inspect("fixture.rs", source).unwrap();
    report
}

fn violations(source: &str) -> String {
    inspect(source).diagnostics.join("\n")
}

#[test]
fn physical_lines_include_comments_blank_lines_and_both_braces() {
    let body = format!("fn run() {{\n{}\n}}", "// comment\n".repeat(17));
    assert_eq!(inspect(&body).failed, 0);
    let extra_line = body.replace('}', "\n}");
    assert!(violations(&extra_line).contains("body lines 21 > 20"));
    assert_eq!(inspect(&"//\r\n".repeat(500)).oversized, 0);
    assert_eq!(inspect(&"//\r\n".repeat(501)).oversized, 1);
}

#[test]
fn counts_receivers_and_checks_default_methods_and_nested_functions() {
    let source = "
        trait T {
            fn declared(&self);
            fn ok(&self, a: bool, b: u8, c: u8, d: u8) {}
        }
        impl S {
            fn over(&self, a: u8, b: u8, c: u8, d: u8, e: u8) {
                fn nested(x: bool, y: bool) {}
            }
        }";
    let report = inspect(source);
    assert_eq!((report.functions, report.failed), (3, 2));
    assert!(report.diagnostics[0].contains("over: inputs 6 > 5"));
    assert!(report.diagnostics[1].contains("nested: bool inputs 2 > 1"));
}

#[test]
fn flat_match_can_exceed_path_limit_without_deep_nesting() {
    use std::fmt::Write;
    let mut arms = String::new();
    for index in 0..9 {
        write!(arms, "{index} => (),").unwrap();
    }
    let code = format!("fn f() {{ match x {{ {arms} _ => () }} }}");
    assert_eq!(inspect(&code).failed, 0);
    let extra = code.replace("_ =>", "9 => (), _ =>");
    let report = inspect(&extra);
    assert_eq!(report.diagnostics.len(), 1);
    assert!(report.diagnostics[0].contains("cyclomatic complexity 11 > 10"));
}

#[test]
fn depth_and_weight_are_independent_of_path_count() {
    let nested = "if a { while b { for c in d {} } }";
    let code = format!("fn f() {{ {nested} {nested} if e {{ loop {{}} }} }}");
    assert_eq!(inspect(&code).failed, 0);
    let more = code.replace("loop {}", "loop { if x {} }");
    assert!(violations(&more).contains("branch score 18 > 15"));
    let deep = format!("fn f() {{ loop {{ {nested} }} }}");
    assert!(violations(&deep).contains("nesting 4 > 3"));
}

#[test]
fn guards_short_circuit_and_early_exits_add_paths() {
    let source = "fn f() {
        let Some(x) = read()? else { return };
        if let Some(y) = x { run()?; }
        match x { n if a && b || c => test()?, _ => fallback()? }
    }";
    assert!(violations(source).contains("cyclomatic complexity 11 > 10"));
    assert_eq!(inspect(&source.replace("read()?", "read()")).failed, 0);
}

#[test]
fn tests_are_checked_and_syntax_errors_are_not_a_pass() {
    let source = "#[cfg(test)] mod tests { #[test] fn f() { loop { loop { loop { loop {} } } } } }";
    assert_eq!(inspect(source).failed, 1);
    assert!(
        Report::default()
            .inspect("invalid.rs", "fn invalid(")
            .is_err()
    );
}
