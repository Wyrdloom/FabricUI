//! The examples' event loops draw another frame while input waits for one of its own
//! (`WinitInput::has_events`: each key gets a frame, and what comes after a Tab waits for the
//! frame that moves focus), not only while something animates: with only `needs_repaint`,
//! queued input waited for the next event (2026-12-03). The examples are what the website's
//! Getting Started shows.

#[test]
fn every_example_draws_again_while_input_waits() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    // (In the crate's package too: its exclude leaves the examples in)
    let entries = std::fs::read_dir(&dir).expect("the examples' folder");
    let mut loops = 0;
    let mut wrong = Vec::new();
    for entry in entries {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for (i, line) in source.lines().enumerate() {
            if line.trim_start().starts_with("if ") && line.contains(".needs_repaint") {
                loops += 1;
                if !line.contains("has_events()") {
                    wrong.push(format!("{}:{}: {}", path.file_name().unwrap().to_string_lossy(), i + 1, line.trim()));
                }
            }
        }
    }
    assert!(loops > 0, "the examples' loops were found");
    assert!(wrong.is_empty(), "draws again only for needs_repaint:\n{}", wrong.join("\n"));
}
