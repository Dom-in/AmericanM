//! `natives/README.md` lists every function page, under its namespace, with
//! the `apiset` the page names: a page added without its line (or a line
//! left for a page that is gone) fails here.

use std::collections::BTreeSet;
use std::path::Path;

fn natives() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../natives")
}

#[test]
fn the_index_lists_every_page() {
    let root = natives();
    let mut pages = BTreeSet::new();
    for ns in std::fs::read_dir(&root).unwrap().flatten() {
        if !ns.path().is_dir() {
            continue;
        }
        let ns_name = ns.file_name().to_string_lossy().into_owned();
        for page in std::fs::read_dir(ns.path()).unwrap().flatten() {
            let path = page.path();
            if path.extension().is_none_or(|e| e != "md") {
                continue;
            }
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let text = String::from_utf8(std::fs::read(&path).unwrap())
                .unwrap_or_else(|_| panic!("{ns_name}/{name}.md is not UTF-8"));
            let field = |key: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(key))
                    .map(|v| v.trim().to_owned())
                    .unwrap_or_else(|| panic!("{ns_name}/{name}.md has no {key}"))
            };
            assert_eq!(field("ns:"), ns_name, "{ns_name}/{name}.md: ns");
            pages.insert(format!(
                "- [{name}]({ns_name}/{name}.md) ({})",
                field("apiset:")
            ));
        }
    }
    let index = std::fs::read_to_string(root.join("README.md")).unwrap();
    let listed: BTreeSet<String> = index
        .lines()
        .filter(|l| l.starts_with("- ["))
        .map(|l| l.trim_end().to_owned())
        .collect();
    let missing: Vec<_> = pages.difference(&listed).collect();
    let stale: Vec<_> = listed.difference(&pages).collect();
    assert!(
        missing.is_empty() && stale.is_empty(),
        "natives/README.md: missing {missing:#?}, listed without a page {stale:#?}"
    );
}
