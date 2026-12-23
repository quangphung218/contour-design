//! Images uploaded for drafts (a comment not sent yet) over HTTP: kept out
//! of what ships until a comment takes them, deleted when their page's
//! session is released, even when they land after it; comments sent
//! follow their file renamed or moved.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design

use crate::common;

use common::{Daemon, daemon};
use serde_json::{Value, json};

const BOUNDARY: &str = "XDRAFTBOUNDARY";

/// Uploads `name` into `comments/`, for draft session `draft` if any.
async fn upload(d: &Daemon, project: &str, name: &str, draft: Option<&str>) -> Value {
    let mut body =
        format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"dir\"\r\n\r\ncomments\r\n");
    if let Some(s) = draft {
        body.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"draft\"\r\n\r\n{s}\r\n"
        ));
    }
    body.push_str(&format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n--{BOUNDARY}--\r\n"
    ));
    let res = d
        .http
        .post(format!("{}/api/projects/{project}/upload", d.base))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    res.json().await.unwrap()
}

async fn files(d: &Daemon, project: &str) -> Vec<String> {
    let v = d.get_json(&format!("/api/projects/{project}/files")).await;
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap().to_owned())
        .collect()
}

/// Whether `path` is on disk in the project (listed or not).
fn on_disk(d: &Daemon, project: &str, path: &str) -> bool {
    d.state.store.stat_file(project, path).is_ok()
}

async fn zip_names(d: &Daemon, project: &str) -> Vec<String> {
    let bytes = d
        .http
        .get(format!("{}/api/projects/{project}/archive", d.base))
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let mut names: Vec<String> = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..]))
        .unwrap()
        .file_names()
        .map(|n| n.unwrap().into_owned())
        .collect();
    names.sort();
    names
}

async fn release(d: &Daemon, project: &str, session: &str) -> u16 {
    d.post(
        &format!("/api/projects/{project}/drafts/{session}/release"),
        &json!({}),
    )
    .await
    .status()
    .as_u16()
}

async fn comment(
    d: &Daemon,
    project: &str,
    conversation: &str,
    file: &str,
    images: &[&str],
) -> u16 {
    d.post(
        &format!("/api/projects/{project}/conversations/{conversation}/comments"),
        &json!({"filePath": file, "selector": "h1", "note": "Like this", "attachments": images}),
    )
    .await
    .status()
    .as_u16()
}

#[tokio::test]
async fn a_draft_image_ships_only_once_a_comment_takes_it() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": "<h1>A</h1>"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let up = upload(&d, &project, "ref.png", Some("s1")).await;
    let img = up["files"][0]["path"].as_str().unwrap().to_owned();
    assert!(on_disk(&d, &project, &img));
    assert!(
        !files(&d, &project).await.contains(&img),
        "not listed while a draft's (the agent's list_files, the Files panel)"
    );
    assert!(
        !zip_names(&d, &project).await.contains(&img),
        "not in the ZIP while a draft's"
    );
    let assets = d
        .get_json(&format!("/api/library/assets?projectId={project}"))
        .await;
    assert!(
        !assets.to_string().contains(&img),
        "not a Library asset: {assets}"
    );
    let selection = d
        .post(
            &format!("/api/projects/{project}/archive/selection"),
            // By its path, and with its folder.
            &json!({"files": ["index.html", img, "comments/"]}),
        )
        .await;
    assert_eq!(selection.status().as_u16(), 200);
    let bytes = selection.bytes().await.unwrap();
    let zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).unwrap();
    assert!(
        zip.file_names().all(|n| n.unwrap() != img),
        "not in a selection ZIP"
    );
    let dup = d
        .post(&format!("/api/projects/{project}/duplicate"), &json!({}))
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert!(
        !dup["copiedFiles"].to_string().contains(&img),
        "not copied by Duplicate: {dup}"
    );

    // A page whose script loads it: the HTML export does not name it.
    let script = format!("<script>new Image().src = '{img}'</script>");
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "script.html", "content": script}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let missing = async || {
        let res = d
            .post(
                &format!("/api/projects/{project}/export/html"),
                &json!({"fileName": "script.html"}),
            )
            .await;
        assert_eq!(res.status().as_u16(), 200);
        res.headers()
            .get(od_contracts::missing_files::HEADER)
            .map(|v| v.to_str().unwrap().to_owned())
    };
    assert_eq!(missing().await, None, "not named by an HTML export");

    assert_eq!(
        comment(&d, &project, &conversation, "index.html", &[&img]).await,
        200
    );
    assert!(missing().await.unwrap().contains(&img));
    assert!(
        zip_names(&d, &project).await.contains(&img),
        "the comment's now"
    );
    assert_eq!(release(&d, &project, "s1").await, 200);
    assert!(
        files(&d, &project).await.contains(&img),
        "a release leaves it"
    );
}

#[tokio::test]
async fn a_release_deletes_the_session_images_and_any_landing_later() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let mine = upload(&d, &project, "mine.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let theirs = upload(&d, &project, "theirs.png", Some("s2")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let plain = upload(&d, &project, "plain.png", None).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(release(&d, &project, "s1").await, 200);
    let listed = files(&d, &project).await;
    assert!(!listed.contains(&mine), "{listed:?}");
    assert!(
        on_disk(&d, &project, &theirs) && !listed.contains(&theirs),
        "another page's draft stays, not listed"
    );
    assert!(listed.contains(&plain), "an upload of the user's own stays");
    // Upload held past the release: deleted at once, not listed.
    let late = upload(&d, &project, "late.png", Some("s1")).await;
    assert_eq!(late["files"], json!([]));
    assert!(
        !on_disk(&d, &project, "comments/late.png"),
        "the late image is gone"
    );
    assert_eq!(
        release(&d, &project, "a%20b").await,
        400,
        "a bad session id"
    );
}

#[tokio::test]
async fn a_comment_sent_follows_its_file_renamed_or_moved() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let list = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "a.html", "content": "<h1>A</h1>"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        comment(&d, &project, &conversation, "a.html", &[]).await,
        200
    );
    let res = d
        .post(
            &format!("/api/projects/{project}/files/rename"),
            &json!({"from": "a.html", "to": "c.html"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let path = |v: &Value| v["comments"][0]["filePath"].as_str().unwrap().to_owned();
    assert_eq!(path(&d.get_json(&list).await), "c.html", "its pin follows");
    let res = d
        .post(
            &format!("/api/projects/{project}/files/rename"),
            &json!({"from": "c.html", "to": "pages/c.html"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let res = d
        .post(
            &format!("/api/projects/{project}/move-folder"),
            &json!({"from": "pages", "to": "site"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(path(&d.get_json(&list).await), "site/c.html");
}

#[tokio::test]
async fn opening_a_project_sweeps_draft_images_a_day_old() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let old = upload(&d, &project, "old.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let fresh = upload(&d, &project, "fresh.png", Some("s2")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    // A page that crashed a day ago never released `s1`.
    d.state
        .store
        .with_conn(|c| {
            c.execute(
                "UPDATE draft_uploads SET uploaded_at = uploaded_at - ?1 WHERE path = ?2",
                rusqlite::params![od_store::drafts::DRAFT_MAX_AGE_MS + 1, old],
            )?;
            Ok(())
        })
        .unwrap();
    d.get_json(&format!("/api/projects/{project}")).await;
    let listed = files(&d, &project).await;
    assert!(!listed.contains(&old), "{listed:?}");
    assert!(
        on_disk(&d, &project, &fresh),
        "another page's draft of an hour"
    );
}

/// Writes `<img>` into the page with `src`, taking `claim` (a Manual edit
/// image applied).
async fn write_src(d: &Daemon, project: &str, src: &str, claim: &[&str]) -> u16 {
    d.post(
        &format!("/api/projects/{project}/source-edits"),
        &json!({
            "file": "index.html",
            "edits": [{"selector": "html > body:nth-of-type(1) > img:nth-of-type(1)",
                       "expectTag": "img", "attributes": {"src": src}}],
            "label": "Manual edit",
            "claim": claim,
        }),
    )
    .await
    .status()
    .as_u16()
}

#[tokio::test]
async fn a_manual_write_takes_its_draft_image_in_the_same_step() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": "<!doctype html><html><body><img src=\"x.png\"></body></html>"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let img = upload(&d, &project, "hero.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(write_src(&d, &project, &img, &[&img]).await, 200);
    // The release after the write: the page's image stays and ships.
    assert_eq!(release(&d, &project, "s1").await, 200);
    assert!(files(&d, &project).await.contains(&img));
    assert!(zip_names(&d, &project).await.contains(&img));

    // Released before the write: the write is refused, the page untouched.
    let late = upload(&d, &project, "late.png", Some("s2")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(release(&d, &project, "s2").await, 200);
    assert_eq!(write_src(&d, &project, &late, &[&late]).await, 404);
    let page = d
        .http
        .get(format!("{}/api/projects/{project}/raw/index.html", d.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains(&img) && !page.contains(&late), "{page}");

    // A write that fails gives its image back to the draft.
    let other = upload(&d, &project, "other.png", Some("s3")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = d
        .post(
            &format!("/api/projects/{project}/source-edits"),
            &json!({"file": "index.html", "edits": [{"selector": "h9", "attributes": {"src": other}}],
                    "claim": [other]}),
        )
        .await;
    assert!(res.status().as_u16() >= 400);
    assert!(
        !zip_names(&d, &project).await.contains(&other),
        "still a draft's"
    );
}

/// A Manual write marks the draft image it put in the page before the page
/// is written: the store opened again (after a crash) keeps it the page's,
/// never gives it back to the draft (od-store invariant 11).
#[tokio::test]
async fn a_manual_writes_image_stays_the_pages_after_a_restart() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": "<!doctype html><html><body><img src=\"x.png\"></body></html>"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let img = upload(&d, &project, "hero.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(write_src(&d, &project, &img, &[&img]).await, 200);
    // What the next start does, on the same data folder.
    let again = od_store::Store::open(od_store::DataDir::new(&d.data)).unwrap();
    assert!(
        !again
            .unclaimed_draft_uploads(&project)
            .unwrap()
            .contains(&img),
        "the page's image is a draft's again after a restart"
    );
}

/// A Manual write whose images cannot be marked the page's (the disk
/// full): the page is not written, and the image stays the draft's, so a
/// later start or release finds no page pointing at it.
#[tokio::test]
async fn a_manual_write_whose_images_cannot_be_marked_writes_no_page() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let page = "<!doctype html><html><body><img src=\"x.png\"></body></html>";
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": page}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let img = upload(&d, &project, "hero.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    // Only the mark fails: giving the image back (`holders`) still can.
    d.state
        .store
        .with_conn(|c| {
            c.execute_batch(
                "CREATE TEMP TRIGGER disk_full BEFORE UPDATE OF written ON draft_held \
                 BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END",
            )?;
            Ok(())
        })
        .unwrap();
    let status = write_src(&d, &project, &img, &[&img]).await;
    assert!(status >= 500, "{status}");
    let (_, bytes) = d.state.store.read_file(&project, "index.html").unwrap();
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        page,
        "the page was written"
    );
    assert!(
        d.state
            .store
            .unclaimed_draft_uploads(&project)
            .unwrap()
            .contains(&img),
        "the image is no draft's"
    );
}

/// A Manual write whose page is written but whose version fails: the page
/// is put back, and the image (the page's once its text was made, as the
/// put back could fail too) is kept: no release deletes it.
#[cfg(unix)]
#[tokio::test]
async fn a_write_that_fails_after_the_page_is_written_keeps_its_image() {
    use std::os::unix::fs::PermissionsExt;
    let d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": "<!doctype html><html><body><img src=\"x.png\"></body></html>"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let img = upload(&d, &project, "hero.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    // index.html's history can no longer be written: the page is, then
    // put back, as its version is not.
    let root = d
        .state
        .store
        .project_root(&d.state.store.get_project(&project).unwrap())
        .unwrap()
        .dir;
    let versions: Vec<_> = std::fs::read_dir(root.join(".file-versions"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    assert_eq!(versions.len(), 1, "{versions:?}");
    let locked = &versions[0];
    std::fs::set_permissions(locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let status = write_src(&d, &project, &img, &[&img]).await;
    std::fs::set_permissions(locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(status >= 400, "the version failed: {status}");
    let page = d
        .http
        .get(format!("{}/api/projects/{project}/raw/index.html", d.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!page.contains(&img), "the page was not put back: {page}");
    assert_eq!(release(&d, &project, "s1").await, 200);
    assert!(
        files(&d, &project).await.contains(&img),
        "the release deleted an image the page may point to"
    );
}

/// A Manual write that fails writing the page (the folder takes no new
/// file, after the image was claimed) keeps its image claimed: it is not
/// given back, so the same write tried again writes it, and the release
/// after leaves it with the page.
#[cfg(unix)]
#[tokio::test]
async fn a_write_that_fails_writing_the_page_can_be_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": "<!doctype html><html><body><img src=\"x.png\"></body></html>"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let img = upload(&d, &project, "hero.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    // The project folder takes no new file: the page cannot be replaced.
    let root = d
        .state
        .store
        .project_root(&d.state.store.get_project(&project).unwrap())
        .unwrap()
        .dir;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
    let status = write_src(&d, &project, &img, &[&img]).await;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(status >= 400, "the page could not be written: {status}");
    // Try again: written, and the image is the page's.
    assert_eq!(write_src(&d, &project, &img, &[&img]).await, 200);
    assert_eq!(release(&d, &project, "s1").await, 200);
    assert!(files(&d, &project).await.contains(&img));
    assert!(zip_names(&d, &project).await.contains(&img));
}

/// The prompt handed to a coding agent lists the project's files, not the
/// images of a comment not sent yet.
#[tokio::test]
async fn the_handoff_prompt_leaves_draft_images_out() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let draft = upload(&d, &project, "draft.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let mine = upload(&d, &project, "mine.png", None).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let prompt = d
        .get_json(&format!("/api/projects/{project}/handoff"))
        .await["prompt"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(prompt.contains(&format!("`{mine}`")), "{prompt}");
    assert!(!prompt.contains(&draft), "{prompt}");
}

/// Uploads `names` in one request into `comments/`, for draft session
/// `draft` if any. Returns the status and the files answered.
async fn upload_all(
    d: &Daemon,
    project: &str,
    names: &[&str],
    draft: Option<&str>,
) -> (u16, Value) {
    let mut body =
        format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"dir\"\r\n\r\ncomments\r\n");
    if let Some(s) = draft {
        body.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"draft\"\r\n\r\n{s}\r\n"
        ));
    }
    for name in names {
        body.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n<p>{name}</p>\r\n"
        ));
    }
    body.push_str(&format!("--{BOUNDARY}--\r\n"));
    let res = d
        .http
        .post(format!("{}/api/projects/{project}/upload", d.base))
        .header(
            "content-type",
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(body)
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

/// QA-105: a draft's image the database cannot record is not kept as a
/// plain project file; Try again lands it at the same name, not `-1`.
#[tokio::test]
async fn a_draft_image_the_database_cannot_record_is_not_kept() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    d.state
        .store
        .with_conn(|c| {
            c.execute_batch(
                "CREATE TRIGGER no_draft BEFORE INSERT ON draft_uploads \
                 BEGIN SELECT RAISE(ABORT, 'busy'); END;",
            )?;
            Ok(())
        })
        .unwrap();
    let (status, v) = upload_all(&d, &project, &["shot.png"], Some("s1")).await;
    assert!(status >= 500, "the record failed: {status} {v}");
    assert!(
        !on_disk(&d, &project, "comments/shot.png"),
        "the image not recorded stays in the project"
    );
    d.state
        .store
        .with_conn(|c| Ok(c.execute_batch("DROP TRIGGER no_draft;")?))
        .unwrap();
    let (status, v) = upload_all(&d, &project, &["shot.png"], Some("s1")).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["files"][0]["path"], "comments/shot.png", "Try again: {v}");
}

/// An upload of several files is all or nothing: one refused (a page
/// whose history folder is a link) and the ones before it are gone too,
/// so trying again does not add `-1` copies. The same with a draft.
#[cfg(unix)]
#[tokio::test]
async fn an_upload_one_file_of_which_fails_keeps_none() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let root = d
        .state
        .store
        .project_root(&d.state.store.get_project(&project).unwrap())
        .unwrap()
        .dir;
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), root.join(".file-versions")).unwrap();
    for draft in [None, Some("s1")] {
        let (status, v) = upload_all(&d, &project, &["a.png", "b.html", "c.png"], draft).await;
        assert!(status >= 400, "b.html refused: {status} {v}");
        let left: Vec<_> = std::fs::read_dir(root.join("comments"))
            .map(|r| r.map(|e| e.unwrap().file_name()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "{draft:?}: kept {left:?}");
    }
    std::fs::remove_file(root.join(".file-versions")).unwrap();
    let (status, v) = upload_all(&d, &project, &["a.png", "b.html"], None).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["files"][0]["path"], "comments/a.png", "Try again: {v}");
}

/// The agent writes the page (its shell: no lock of the store) once the
/// edit's page is made and before it is moved into place: the edit is made
/// again on the agent's page, where its element is gone, so nothing is
/// written and its image goes back to the draft (od-server invariant 7).
#[tokio::test]
async fn a_manual_write_raced_by_an_agent_gives_its_image_back() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": "index.html", "content": "<!doctype html><html><body><img src=\"x.png\"></body></html>"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let img = upload(&d, &project, "hero.png", Some("s1")).await["files"][0]["path"]
        .as_str()
        .unwrap()
        .to_owned();
    let page = d.data.join("projects").join(&project).join("index.html");
    let at = page.clone();
    let agent = "<!doctype html><html><body><p>agent</p></body></html>";
    od_store::files::agent_hook::arm(&page, 1, move || std::fs::write(&at, agent).unwrap());
    assert!(write_src(&d, &project, &img, &[&img]).await >= 400);
    assert!(
        !od_store::files::agent_hook::armed(&page),
        "the agent never wrote"
    );
    assert_eq!(std::fs::read_to_string(&page).unwrap(), agent);
    assert!(
        !zip_names(&d, &project).await.contains(&img),
        "still the page's"
    );
    assert_eq!(release(&d, &project, "s1").await, 200);
    assert!(
        !files(&d, &project).await.contains(&img),
        "the draft's image stayed"
    );
}
