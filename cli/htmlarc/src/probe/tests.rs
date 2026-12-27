use std::path::Path;

use insta::assert_snapshot;

use super::{Filter, HtmlArchive, ProbeExpression, probe};

/// Probe the real pages in `src/testdata` through the same sweep the command runs.
#[test]
fn probe_integration_test() {
    let archive: &'static HtmlArchive = Box::leak(Box::new(
        HtmlArchive::open(Path::new("src/testdata")).unwrap(),
    ));
    let expressions: &'static [ProbeExpression<'static>] =
        Box::leak(Box::new([ProbeExpression::try_from(
            "div, section, h2, h3, table, ol => HtmlFmt[id][class]",
        )
        .unwrap()]));
    let filter: &'static Filter = Box::leak(Box::new(Filter::new(Vec::new(), Vec::new()).unwrap()));

    assert_snapshot!(probe(archive, expressions, filter).to_pretty_string());
}
