mod common;

use common::Repo;
use diffity_desktop_lib::core::placement::{create_thread, list_threads};
use diffity_desktop_lib::core::repo_threads::list_repo_threads;
use diffity_desktop_lib::core::types::{CodeState, NewThread, Side, Thread, TREE_REF};
use diffity_desktop_lib::core::Store;

const BASE: &str = "alpha line one\nbeta line two\ngamma line three\ndelta line four\nepsilon line five\n";

fn input(session_id: &str, side: Side, lines: (u32, u32), anchor: Option<&str>) -> NewThread {
    NewThread {
        session_id: session_id.to_string(),
        file_path: "a.txt".into(),
        side,
        start_line: lines.0,
        end_line: lines.1,
        body: "look".into(),
        severity: None,
        anchor_content: anchor.map(str::to_string),
        author_type: None,
        author_name: None,
        pending: None,
        view_ref: None,
        promoted_from: None,
        anchor_blob: None,
    }
}

fn setup(view: &str) -> (Repo, Store, String, String) {
    let repo = Repo::empty();
    repo.write("a.txt", BASE);
    repo.commit("base");
    let store = Store::open_in_memory().unwrap();
    let path = repo.path.to_string_lossy().into_owned();
    let session = store.get_or_create_session(&path, view).unwrap();
    (repo, store, path, session.id)
}

fn only(store: &Store, session: &str) -> Thread {
    let mut threads = list_threads(store, session, None).unwrap();
    assert_eq!(threads.len(), 1);
    threads.remove(0)
}

fn position(store: &Store, session: &str) -> (u32, u32, CodeState) {
    let t = only(store, session);
    (t.start_line, t.end_line, t.code)
}

#[test]
fn comment_follows_its_code_and_comes_back() {
    let (repo, store, _, session) = setup("work");
    let edited = BASE.replace("gamma", "GAMMA");
    repo.write("a.txt", &edited);
    create_thread(&store, input(&session, Side::New, (3, 3), Some("GAMMA line three"))).unwrap();
    repo.write("a.txt", &format!("new top\nanother\n{edited}"));
    assert_eq!(position(&store, &session), (5, 5, CodeState::Same));
    repo.write("a.txt", &edited.replace("GAMMA line three", "GAMMA line 3"));
    assert_eq!(position(&store, &session), (3, 3, CodeState::Changed));
    repo.write("a.txt", &edited.replace("GAMMA line three\n", ""));
    assert_eq!(position(&store, &session).2, CodeState::Removed);
    repo.write("a.txt", &edited);
    assert_eq!(position(&store, &session), (3, 3, CodeState::Same));
    assert_eq!(store.list_threads(&session, None).unwrap()[0].start_line, 3);
}

#[test]
fn survives_a_commit_with_edits_above() {
    let (repo, store, path, session) = setup("work");
    let edited = BASE.replace("delta", "DELTA");
    repo.write("a.txt", &edited);
    create_thread(&store, input(&session, Side::New, (4, 4), Some("DELTA line four"))).unwrap();
    repo.write("a.txt", &format!("top\n{edited}"));
    repo.commit("done");
    let listed = list_repo_threads(&store, &path, 3).unwrap();
    assert_eq!((listed[0].start_line, listed[0].moved_to.is_some()), (5, true));
}

#[test]
fn deleted_line_comment_is_found_in_the_commit() {
    let (repo, store, path, session) = setup("work");
    repo.write("a.txt", &BASE.replace("gamma line three\n", ""));
    create_thread(&store, input(&session, Side::Old, (3, 3), Some("gamma line three"))).unwrap();
    assert_eq!(position(&store, &session), (3, 3, CodeState::Same));
    repo.commit("remove");
    let listed = list_repo_threads(&store, &path, 3).unwrap();
    assert!(listed[0].moved_to.is_some());
}

#[test]
fn a_comment_written_on_an_older_diff_lands_on_its_code() {
    let (repo, store, _, session) = setup("work");
    repo.write("a.txt", &format!("one\ntwo\n{BASE}"));
    create_thread(&store, input(&session, Side::New, (2, 2), Some("beta line two"))).unwrap();
    assert_eq!(position(&store, &session), (4, 4, CodeState::Same));
}

#[test]
fn agent_comments_without_a_snippet_get_one() {
    let (repo, store, _, session) = setup(TREE_REF);
    create_thread(&store, input(&session, Side::New, (2, 3), None)).unwrap();
    assert_eq!(only(&store, &session).anchor_content.as_deref(), Some("beta line two\ngamma line three"));
    repo.write("a.txt", &format!("top\n{BASE}"));
    assert_eq!(position(&store, &session), (3, 4, CodeState::Same));
}

#[test]
fn older_comments_move_by_their_snippet() {
    let (repo, store, _, session) = setup("work");
    store.create_thread(&input(&session, Side::New, (2, 2), Some("beta line two"))).unwrap();
    repo.write("a.txt", &format!("top\n{BASE}"));
    assert_eq!(position(&store, &session), (3, 3, CodeState::Same));
}

#[test]
fn staged_view_reads_the_index() {
    let (repo, store, _, session) = setup("staged");
    let staged = BASE.replace("beta", "BETA");
    repo.write("a.txt", &staged);
    repo.git(&["add", "a.txt"]);
    create_thread(&store, input(&session, Side::New, (2, 2), Some("BETA line two"))).unwrap();
    repo.write("a.txt", &format!("top\n{staged}"));
    assert_eq!(position(&store, &session), (2, 2, CodeState::Same));
    repo.git(&["add", "a.txt"]);
    assert_eq!(position(&store, &session), (3, 3, CodeState::Same));
}

#[test]
fn deleted_file_and_whole_file_comments_stay_put() {
    let (repo, store, _, session) = setup("work");
    create_thread(&store, input(&session, Side::New, (2, 2), Some("beta line two"))).unwrap();
    std::fs::remove_file(repo.path.join("a.txt")).unwrap();
    assert_eq!(position(&store, &session), (2, 2, CodeState::Same));
    let other = store.get_or_create_session(&repo.path.to_string_lossy(), "staged").unwrap();
    create_thread(&store, input(&other.id, Side::New, (0, 0), None)).unwrap();
    assert_eq!(position(&store, &other.id), (0, 0, CodeState::Same));
}

#[test]
fn undo_keeps_the_original_position() {
    let (repo, store, _, session) = setup("work");
    let thread = create_thread(&store, input(&session, Side::New, (2, 2), Some("beta line two"))).unwrap();
    repo.write("a.txt", &format!("top\n{BASE}"));
    let snapshot = store.delete_thread(&thread.id).unwrap();
    store.restore_thread(&snapshot).unwrap();
    assert_eq!(store.get_thread(&thread.id).unwrap().start_line, 2);
    assert_eq!(position(&store, &session), (3, 3, CodeState::Same));
}
