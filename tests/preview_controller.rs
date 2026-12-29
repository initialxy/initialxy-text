use gtk::prelude::*;
use gtk4 as gtk;
use initialxy_text::config::Config;
use initialxy_text::features::preview::PreviewController;
use initialxy_text::font::{FontInputs, FontModel};
use initialxy_text::preview::RenderOp;
use initialxy_text::tab::TabKind;
use initialxy_text::worker::WorkerResult;
use initialxy_text::workspace::Workspace;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn test_model(size: f64) -> FontModel {
    FontModel::resolve(&Config::default(), &FontInputs::default(), None).with_base_px(size)
}

#[gtk::test]
fn preview_controller_generations_and_routing() {
    let controller = PreviewController::new();
    let a = Path::new("/tmp/a.md");
    let b = Path::new("/tmp/b.md");
    let a_generation = controller.invalidate(a);
    let b_generation = controller.invalidate(b);
    controller.invalidate(a);
    assert!(controller.generation_value(a) > a_generation);
    assert_eq!(controller.generation_value(b), b_generation);

    let controller = PreviewController::new();
    let mut workspace = Workspace::new();
    let leaf = workspace.create_leaf();
    workspace.attach_root(leaf);
    let source = PathBuf::from("/tmp/a.md");
    let entry = controller.create_tab(source.clone(), &mut workspace, &test_model(13.0));
    let uid = entry.uid;
    workspace.add_tab(leaf, uid);
    let mut tabs = BTreeMap::new();
    tabs.insert(uid, entry);
    let TabKind::Preview(preview) = &tabs.get(&uid).unwrap().kind else {
        panic!("expected preview tab");
    };
    {
        let preview = preview.borrow();
        assert!(preview.loading.get());
        let start = preview.buffer.start_iter();
        let end = preview.buffer.end_iter();
        assert_eq!(preview.buffer.text(&start, &end, false), "");
    }

    assert_eq!(
        controller.locate(&tabs, &workspace, &source),
        Some((leaf, 0))
    );
    assert_eq!(
        controller.locate(&tabs, &workspace, Path::new("/tmp/b.md")),
        None
    );

    let generation = controller.invalidate(&source);
    let result = WorkerResult::Preview {
        generation,
        source_path: source.clone(),
        batch: initialxy_text::preview::RenderBatch::from_ops(vec![RenderOp::Text {
            text: "new".into(),
            tags: vec!["body".into()],
        }]),
    };
    assert!(controller.apply(result, &tabs, &source));
    let TabKind::Preview(preview) = &tabs.get(&uid).unwrap().kind else {
        panic!("expected preview tab");
    };
    let preview = preview.borrow();
    let start = preview.buffer.start_iter();
    let end = preview.buffer.end_iter();
    assert_eq!(preview.buffer.text(&start, &end, false), "new");
    assert!(!preview.loading.get());

    // Invalidating another source must not stale this result.
    controller.invalidate(Path::new("/tmp/b.md"));
    let independent = WorkerResult::Preview {
        generation,
        source_path: source.clone(),
        batch: initialxy_text::preview::RenderBatch::from_ops(Vec::new()),
    };
    assert!(controller.apply(independent, &tabs, &source));

    // A newer request for the same source does stale it.
    controller.invalidate(&source);
    let stale = WorkerResult::Preview {
        generation,
        source_path: source.clone(),
        batch: initialxy_text::preview::RenderBatch::from_ops(Vec::new()),
    };
    assert!(!controller.apply(stale, &tabs, &source));

    let wrong_source = WorkerResult::Preview {
        generation,
        source_path: PathBuf::from("/tmp/b.md"),
        batch: initialxy_text::preview::RenderBatch::from_ops(Vec::new()),
    };
    assert!(!controller.apply(wrong_source, &tabs, &source));
}

#[gtk::test]
#[allow(deprecated)]
fn shared_table_provider_updates_existing_tabs() {
    let controller = PreviewController::new();
    // Both CSS providers are lazily shared, not per-tab.
    assert_eq!(
        controller.shared_css_provider(),
        controller.shared_css_provider()
    );
    assert_eq!(
        controller.shared_table_css_provider(),
        controller.shared_table_css_provider()
    );
    let mut workspace = Workspace::new();
    let first = controller.create_tab(
        PathBuf::from("/tmp/a.md"),
        &mut workspace,
        &test_model(13.0),
    );
    let second = controller.create_tab(
        PathBuf::from("/tmp/b.md"),
        &mut workspace,
        &test_model(13.0),
    );
    let TabKind::Preview(first_preview) = &first.kind else {
        panic!("expected first preview");
    };
    let TabKind::Preview(second_preview) = &second.kind else {
        panic!("expected second preview");
    };
    let markdown = "| A | B |\n|---|---|\n| one | two |\n";
    initialxy_text::preview_view::render(&first_preview.borrow(), markdown);
    initialxy_text::preview_view::render(&second_preview.borrow(), markdown);
    let first_label = {
        let preview = first_preview.borrow();
        let grids = preview.table_grids.borrow();
        grids[0]
            .first_child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
    };
    let second_label = {
        let preview = second_preview.borrow();
        let grids = preview.table_grids.borrow();
        grids[0]
            .first_child()
            .unwrap()
            .downcast::<gtk::Label>()
            .unwrap()
    };
    assert_eq!(first_label.style_context().padding().top() as i32, 6);
    assert_eq!(second_label.style_context().padding().top() as i32, 6);

    first_preview.borrow().set_typography(&test_model(18.0));
    for _ in 0..20 {
        glib::MainContext::default().iteration(false);
    }
    assert_eq!(first_label.style_context().padding().top() as i32, 8);
    assert_eq!(second_label.style_context().padding().top() as i32, 8);
}
