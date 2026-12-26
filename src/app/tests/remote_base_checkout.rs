use super::*;

fn remote_checkout_item(app: &App, branch: &RemoteBranchInfo) -> MenuItem {
    app.build_remote_menu_for(branch)
        .into_iter()
        .find(|item| item.action == BranchAction::CheckoutRemote)
        .expect("remote Checkout row")
}

#[test]
fn remote_checkout_allows_base_without_local_base() {
    let tmpdir = tempfile::tempdir().expect("temp repo");
    let app = App::new(
        tmpdir.path().to_path_buf(),
        "main".into(),
        Config::default(),
    );
    let base = RemoteBranchInfo {
        is_base: true,
        has_local: false,
        ..remote("origin/main", "main")
    };

    let item = remote_checkout_item(&app, &base);

    assert!(item.enabled);
    assert_eq!(item.reason, None);
}

#[test]
fn remote_checkout_blocks_base_when_local_base_exists() {
    let tmpdir = tempfile::tempdir().expect("temp repo");
    let app = App::new(
        tmpdir.path().to_path_buf(),
        "main".into(),
        Config::default(),
    );
    let base = RemoteBranchInfo {
        is_base: true,
        has_local: true,
        ..remote("origin/main", "main")
    };

    let item = remote_checkout_item(&app, &base);

    assert!(!item.enabled);
    assert_eq!(item.reason.as_deref(), Some("local exists"));
}
