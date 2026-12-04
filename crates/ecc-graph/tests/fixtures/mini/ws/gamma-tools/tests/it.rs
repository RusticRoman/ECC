use gamma_tools::used_by_integration;

#[test]
fn integration_calls_it() {
    assert_eq!(used_by_integration(), 8);
}

#[test]
fn tallies() {
    assert_eq!(beta::tally::sum(), 3);
}
