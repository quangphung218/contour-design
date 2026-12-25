//! Preview tools over HTTP (spec 1.2): lint, edits written back to the
//! source as manual versions, the deliverable check after a run.

#![allow(clippy::unwrap_used)] // test helpers fail loudly by design
#![cfg_attr(not(unix), allow(dead_code, unused_imports))] // helpers of the `sh` mock tests

use crate::common;

use common::{PROBES, daemon, end_of, write_mock};
use serde_json::{Value, json};

async fn write(d: &common::Daemon, project: &str, name: &str, content: &str) {
    let res = d
        .post(
            &format!("/api/projects/{project}/files"),
            &json!({"name": name, "content": content}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
}

async fn read(d: &common::Daemon, project: &str, name: &str) -> String {
    d.http
        .get(format!("{}/api/projects/{project}/files/{name}", d.base))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap()
}

async fn status_and_json(res: reqwest::Response) -> (u16, Value) {
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn lint_posted_html_and_project_files() {
    let d = daemon().await;
    let (status, body) = status_and_json(
        d.post(
            "/api/artifacts/lint",
            &json!({"html": "<h3>🚀 Fast</h3><p>Lorem ipsum</p>"}),
        )
        .await,
    )
    .await;
    assert_eq!(status, 200);
    let ids: Vec<&str> = body["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["emoji-icon", "filler-copy"]);
    assert_eq!(body["findings"][0]["severity"], "P0");
    assert!(
        body["agentMessage"]
            .as_str()
            .unwrap()
            .contains("2 P0 (must fix)")
    );
    let (status, _) =
        status_and_json(d.post("/api/artifacts/lint", &json!({"html": ""})).await).await;
    assert_eq!(status, 400);

    let (project, _) = d.project().await;
    write(&d, &project, "pages/index.html", "<p>10× faster</p>").await;
    write(&d, &project, "a.css", "p{}").await;
    let body = d
        .get_json(&format!("/api/projects/{project}/lint/pages/index.html"))
        .await;
    assert_eq!(body["findings"][0]["id"], "invented-metric");
    let clean = d
        .get_json(&format!("/api/projects/{project}/lint/a.css"))
        .await;
    assert_eq!(clean["error"]["code"], "UNSUPPORTED_MEDIA_TYPE");
    let missing = d
        .http
        .get(format!("{}/api/projects/{project}/lint/nope.html", d.base))
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status().as_u16(), 404);
}

/// #666: the preview shows a page, the user starts a change on one of
/// several elements that read the same, and an agent writes the file.
#[tokio::test]
async fn a_change_started_on_an_older_page_is_not_written_to_a_twin() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let card = |n: u32| format!("<div><h2>Card {n}</h2><p>10 USD</p></div>");
    let page = |cards: &[u32]| {
        let all: String = cards.iter().map(|n| card(*n)).collect();
        format!("<!doctype html><html><body>{all}</body></html>")
    };
    write(&d, &project, "index.html", &page(&[1, 2, 3])).await;
    let price = "html > body:nth-of-type(1) > div:nth-of-type(2) > p:nth-of-type(1)";
    let read = |page: Option<String>| {
        let (d, project) = (&d, &project);
        async move {
            status_and_json(
                d.post(
                    &format!("/api/projects/{project}/source-element"),
                    &json!({"file": "index.html", "selector": price, "page": page}),
                )
                .await,
            )
            .await
        }
    };
    let (_, el) = read(None).await;
    assert_eq!(el["place"]["twin"], true, "{el}");
    let edit = |place: Value| {
        let (d, project) = (&d, &project);
        async move {
            status_and_json(
                d.post(
                    &format!("/api/projects/{project}/source-edits"),
                    &json!({"file": "index.html", "edits": [{
                        "selector": price, "text": "30 USD", "expectText": "10 USD",
                        "expectPlace": place,
                    }]}),
                )
                .await,
            )
            .await
        }
    };
    write(&d, &project, "index.html", &page(&[0, 1, 2, 3])).await;
    for place in [el["place"].clone(), Value::Null] {
        let (status, body) = edit(place).await;
        assert_eq!(status, 409, "{body}");
    }
    write(&d, &project, "index.html", &page(&[1, 2, 3, 4])).await;
    let (status, done) = edit(el["place"].clone()).await;
    assert_eq!(status, 200, "{done}");
    // The place is told only for the page the preview shows.
    let (_, now) = read(done["tag"].as_str().map(str::to_owned)).await;
    assert!(now["place"].is_object(), "{now}");
    let (_, old) = read(done["tagBefore"].as_str().map(str::to_owned)).await;
    assert!(old["place"].is_null() && old["text"] == "30 USD", "{old}");
}

/// #696: a Save of several elements that is refused writes none of them, and
/// says which one was refused.
#[tokio::test]
async fn a_refused_write_says_which_of_its_edits() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let html = "<html><body><h1>Shop</h1><p>10 USD</p></body></html>";
    write(&d, &project, "index.html", html).await;
    let body = |price: &str| {
        json!({"file": "index.html", "edits": [
            {"selector": "h1", "style": {"color": "red"}, "expectText": "Shop"},
            {"selector": "p", "style": {"color": "red"}, "expectText": price},
        ]})
    };
    let path = format!("/api/projects/{project}/source-edits");
    let (status, answer) = status_and_json(d.post(&path, &body("20 USD")).await).await;
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["error"]["params"]["edit"], json!("1"), "{answer}");
    assert_eq!(read(&d, &project, "index.html").await, html);
    let (status, answer) = status_and_json(d.post(&path, &body("10 USD")).await).await;
    assert_eq!(status, 200, "{answer}");
}

/// #692: an element a script of the page makes is refused with a code of
/// its own, read or written; nothing else is taken for one.
#[tokio::test]
async fn an_element_the_source_does_not_have_has_its_own_code() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let html = "<html><body><h1>Shop</h1><p>10 USD</p><p>10 USD</p><p id=\"t\">Old</p>\
        <ul><li>One<li>Two</ul><table><tr><td>Cell</td></tr></table>\
        <div id=\"m\"></div><script>m.innerHTML = '<h3>Lotus</h3><p>10 USD</p>'</script></body></html>";
    write(&d, &project, "index.html", html).await;
    let at = |step: &str| format!("html > body:nth-of-type(1) > {step}");
    let post = |route: &str, body: Value| {
        let (d, url) = (&d, format!("/api/projects/{project}/{route}"));
        async move { status_and_json(d.post(&url, &body).await).await }
    };
    let read = |selector: String, text: &str, page: Option<&str>| json!({"file": "index.html", "selector": selector, "expectText": text, "page": page});
    let edits = |edit: Value| json!({"file": "index.html", "edits": [edit]});
    let refused = |(status, body): (u16, Value)| {
        assert_eq!(status, 409, "{body}");
        body["error"]["code"].as_str().unwrap().to_owned()
    };
    let lotus = at("div:nth-of-type(1) > h3:nth-of-type(1)");
    let twin = at("div:nth-of-type(1) > p:nth-of-type(1)");
    let by_id = "[data-od-id=\"made\"]".to_owned();
    // In the source, but not where the browser has them.
    let item = at("ul:nth-of-type(1) > li:nth-of-type(2)");
    let cell =
        at("table:nth-of-type(1) > tbody:nth-of-type(1) > tr:nth-of-type(1) > td:nth-of-type(1)");
    for (made, text) in [
        (&lotus, "Lotus"),
        (&twin, "10 USD"),
        (&by_id, "Made"),
        (&item, "Two"),
        (&cell, "Cell"),
    ] {
        let body = read(made.clone(), text, None);
        assert_eq!(
            refused(post("source-element", body).await),
            "ELEMENT_NOT_IN_SOURCE"
        );
        for change in [
            json!({"selector": made, "text": "New", "expectText": text}),
            json!({"selector": made, "style": {"color": "red"}}),
            json!({"selector": made, "remove": true}),
        ] {
            let answer = post("source-edits", edits(change.clone())).await;
            assert_eq!(refused(answer), "ELEMENT_NOT_IN_SOURCE", "{change}");
        }
    }
    // Those of the source, alike or not, are read.
    for n in [1, 2] {
        let body = read(at(&format!("p:nth-of-type({n})")), "10 USD", None);
        let (status, el) = post("source-element", body).await;
        assert_eq!(status, 200, "{el}");
    }
    // One whose text a script changed is in the source.
    let changed = at("p:nth-of-type(3)");
    let body = read(changed.clone(), "New", None);
    assert_eq!(refused(post("source-element", body).await), "CONFLICT");
    let edit = json!({"selector": changed, "text": "Newer", "expectText": "New"});
    assert_eq!(refused(post("source-edits", edits(edit)).await), "CONFLICT");
    // The page shown is this file: only a script can have changed it (#705).
    // Its text is not written; all else of it can be.
    let (_, el) = post("source-element", read(changed.clone(), "Old", None)).await;
    assert!(el["textByScript"].is_null(), "{el}");
    let tag = {
        let edit = json!({"selector": at("h1:nth-of-type(1)"), "text": "Store"});
        let (status, done) = post("source-edits", edits(edit)).await;
        assert_eq!(status, 200, "{done}");
        done["tag"].as_str().unwrap().to_owned()
    };
    let (status, el) = post(
        "source-element",
        read(changed.clone(), "New", Some(tag.as_str())),
    )
    .await;
    assert_eq!(status, 200, "{el}");
    assert_eq!(
        (&el["textByScript"], &el["text"]),
        (&json!(true), &json!("Old"))
    );
    let mut body = edits(json!({"selector": changed, "text": "Newer", "expectText": "New"}));
    body["page"] = json!(tag);
    assert_eq!(
        refused(post("source-edits", body).await),
        "ELEMENT_NOT_IN_SOURCE"
    );
    // A style asks for what the source read when it was tried: that this is
    // not so is told as a change, also of the very page shown.
    let mut body =
        edits(json!({"selector": changed, "style": {"color": "red"}, "expectText": "New"}));
    body["page"] = json!(tag);
    assert_eq!(refused(post("source-edits", body).await), "CONFLICT");
    // One the bridge knows a script made, whatever the file is by now.
    let made = at("p:nth-of-type(1):not([data-od-made])");
    for page in [None, Some("another"), Some(tag.as_str())] {
        let body = read(made.clone(), "10 USD", page);
        assert_eq!(
            refused(post("source-element", body).await),
            "ELEMENT_NOT_IN_SOURCE",
            "{page:?}"
        );
        let mut body = edits(json!({"selector": made, "text": "1", "expectText": "10 USD"}));
        body["page"] = json!(page);
        assert_eq!(
            refused(post("source-edits", body).await),
            "ELEMENT_NOT_IN_SOURCE",
            "{page:?}"
        );
    }
    // The page shown is not this file any more: an agent took it out.
    let second = at("p:nth-of-type(2)");
    let (_, el) = post("source-element", read(second.clone(), "10 USD", None)).await;
    let other = html
        .replacen("<p>10 USD</p>", "", 1)
        .replace("<p id=\"t\">Old</p>", "");
    write(&d, &project, "index.html", &other).await;
    let old_page = read(second.clone(), "10 USD", Some("another"));
    assert_eq!(refused(post("source-element", old_page).await), "CONFLICT");
    for (place, page) in [(el["place"].clone(), None), (Value::Null, Some("another"))] {
        let mut body = edits(json!({"selector": second, "text": "12 USD",
            "expectText": "10 USD", "expectPlace": place}));
        body["page"] = json!(page);
        assert_eq!(
            refused(post("source-edits", body).await),
            "CONFLICT",
            "{page:?}"
        );
    }
    // Neither says so: the source of now is all that is known.
    let edit = json!({"selector": second, "text": "12 USD"});
    assert_eq!(
        refused(post("source-edits", edits(edit)).await),
        "ELEMENT_NOT_IN_SOURCE"
    );
}

/// #675 review 3: a write says where it leaves the elements other changes
/// are kept for, if they were still the same right before it.
#[tokio::test]
async fn a_write_says_where_the_held_elements_are_now() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let html = "<html><body><h2>One</h2><p>10</p><p>10</p></body></html>";
    write(&d, &project, "index.html", html).await;
    let at = |step: &str| format!("html > body:nth-of-type(1) > {step}");
    let post = |route: &str, body: Value| {
        let (d, url) = (&d, format!("/api/projects/{project}/{route}"));
        async move { status_and_json(d.post(&url, &body).await).await }
    };
    let second = at("p:nth-of-type(2)");
    let read = json!({"file": "index.html", "selector": second});
    let (_, el) = post("source-element", read.clone()).await;
    let mut other = el["place"].clone();
    other["own"] = json!(1);
    let (status, done) = post(
        "source-edits",
        json!({"file": "index.html",
            "edits": [{"selector": at("h2:nth-of-type(1)"), "text": "Two"}],
            "held": [{"selector": second, "place": el["place"]},
                {"selector": second, "place": other}]}),
    )
    .await;
    assert_eq!(status, 200, "{done}");
    let (_, now) = post("source-element", read).await;
    assert_ne!(now["place"], el["place"]);
    assert_eq!(
        done["followed"],
        json!([{"selector": second, "was": el["place"], "now": now["place"]}])
    );
}

/// An undo says where it leaves the elements held by then, also those of a
/// change begun after the step; not when it cannot tell which one is which.
#[tokio::test]
async fn a_restore_says_where_the_held_elements_are_now() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let card = |n: u32| format!("<section><h2>Card {n}</h2><p>10 USD</p></section>");
    let cards = |list: &[u32]| list.iter().map(|n| card(*n)).collect::<String>();
    let page = format!("<html><body>{}</body></html>", cards(&[1, 2, 3]));
    let post = |route: String, body: Value| {
        let (d, url) = (&d, format!("/api/projects/{project}/{route}"));
        async move { status_and_json(d.post(&url, &body).await).await }
    };
    let at = |n: u32, step: &str| {
        format!("html > body:nth-of-type(1) > section:nth-of-type({n}) > {step}:nth-of-type(1)")
    };
    let price = at(2, "p");
    let place = async |selector: &str| {
        let read = json!({"file": "index.html", "selector": selector});
        post("source-element".to_owned(), read).await.1["place"].clone()
    };
    let body = "html > body:nth-of-type(1)";
    let swapped = format!("<body>{}</body>", cards(&[1, 3, 2]));
    let text = |n: u32| json!([{"selector": at(n, "h2"), "text": "Typed"}]);
    let around = json!([
        {"selector": at(1, "h2"), "style": {"color": "red"}},
        {"selector": at(3, "h2"), "style": {"color": "red"}},
    ]);
    // (what the step did, whether the undo sends it, what the price is called
    // before the undo if it is followed)
    let moves = |edits: Value| (edits, true, Some(at(1, "p")));
    let first = "html > body:nth-of-type(1) > section:nth-of-type(1)";
    let html = json!([{"selector": first, "outerHtml": "<div>New</div>"}]);
    for (edits, said, followed) in [
        (text(1), true, Some(price.clone())),
        (text(1), false, None),
        (text(3), true, Some(price.clone())),
        (around, true, Some(price.clone())),
        (
            json!([{"selector": body, "outerHtml": swapped}]),
            true,
            Some(at(3, "p")),
        ),
        (html.clone(), false, None),
        moves(html),
        moves(json!([{"selector": first, "remove": true}])),
    ] {
        write(&d, &project, "index.html", &page).await;
        let was = place(&price).await;
        let req = json!({
            "file": "index.html",
            "edits": edits,
            "held": [{"selector": price, "place": was}],
        });
        let (status, done) = post("source-edits".to_owned(), req).await;
        assert_eq!(status, 200, "{done}");
        let now = followed.clone().unwrap_or_else(|| price.clone());
        let renamed = edits[0].get("outerHtml").is_some() || edits[0].get("remove").is_some();
        let held = if renamed && followed.is_none() {
            json!({"selector": at(1, "p"), "place": place(&at(1, "p")).await})
        } else {
            json!({"selector": now, "place": place(&now).await})
        };
        if renamed {
            // The write says the name too.
            assert_eq!(done["followed"][0]["named"]["selector"], held["selector"]);
            assert_eq!(done["followed"][0]["now"]["own"], held["place"]["own"]);
        }
        let back = done["previousVersionId"].as_str().unwrap();
        let url = format!("files/index.html/versions/{back}/restore");
        let mut req = json!({"expectVersionId": done["version"]["id"], "held": [held]});
        if said {
            req["edits"] = edits.clone();
        }
        let (status, res) = post(url, req).await;
        assert_eq!(status, 200, "{res}");
        let mut want = json!([{"selector": now, "was": held["place"], "now": place(&price).await}]);
        if renamed {
            want[0]["named"] = json!({"selector": price, "tag": "p", "text": "10 USD"});
        }
        let want = if followed.is_some() {
            want
        } else {
            Value::Null
        };
        assert_eq!(res["followed"], want, "{edits} {said}");
    }
    // Said in full, over the limits, with no page named, and as an app that
    // knows none of it asks: each restores, and only the first two follow.
    let said = |edits: usize, held: usize, place: &Value, expect: &Value| {
        json!({
            "expectVersionId": expect,
            "edits": vec![text(1)[0].clone(); edits],
            "held": vec![json!({"selector": price, "place": place}); held],
        })
    };
    for (edits, held, named, count) in [
        (1, 1, true, 1),
        (1, 65, true, 64),
        (201, 1, true, 0),
        (1, 1, false, 0),
        (0, 0, true, 0),
    ] {
        write(&d, &project, "index.html", &page).await;
        let req = json!({"file": "index.html", "edits": text(1)});
        let (_, done) = post("source-edits".to_owned(), req).await;
        let expect = if named {
            done["version"]["id"].clone()
        } else {
            Value::Null
        };
        let back = done["previousVersionId"].as_str().unwrap();
        let mut req = said(edits, held, &place(&price).await, &expect);
        if edits == 0 {
            req = json!({"expectVersionId": expect});
        }
        let url = format!("files/index.html/versions/{back}/restore");
        let (status, res) = post(url, req).await;
        assert_eq!(status, 200, "{res}");
        let followed = res["followed"].as_array().map_or(0, Vec::len);
        assert_eq!(followed, count, "{edits} edits, {held} held: {res}");
    }
}

#[tokio::test]
async fn source_edits_write_back_as_manual_versions() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let page =
        "<!doctype html><html><body><h1 id=\"title\">Tea</h1><p>Hi <b>x</b></p></body></html>";
    write(&d, &project, "index.html", page).await;
    let h1 = "html > body:nth-of-type(1) > h1:nth-of-type(1)";
    let edits = format!("/api/projects/{project}/source-edits");

    let (status, body) = status_and_json(
        d.post(
            &edits,
            &json!({"file": "index.html", "edits": [
                {"selector": h1, "style": {"color": "rgb(10, 125, 59)"}},
                {"selector": h1, "text": "Green tea", "expectText": "Tea"},
            ]}),
        )
        .await,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["version"]["source"], "manual");
    assert_eq!(body["version"]["label"], "Edited in preview");
    assert_eq!(
        read(&d, &project, "index.html").await,
        page.replace(
            "<h1 id=\"title\">Tea</h1>",
            "<h1 id=\"title\" style=\"color: rgb(10, 125, 59)\">Green tea</h1>"
        )
    );
    let history = d
        .get_json(&format!(
            "/api/projects/{project}/files/index.html/versions"
        ))
        .await;
    let versions = history["versions"].as_array().unwrap();
    assert_eq!(versions.last().unwrap()["label"], "Edited in preview");
    assert_eq!(versions.last().unwrap()["current"], true);

    // Refusals leave the file alone.
    let before = read(&d, &project, "index.html").await;
    for (edit, code) in [
        (
            json!({"selector": h1, "text": "X", "expectText": "Tea"}),
            409,
        ),
        (
            json!({"selector": "html > body:nth-of-type(1) > p:nth-of-type(1)", "text": "X"}),
            409,
        ),
        (json!({"selector": "h9", "style": {"color": "red"}}), 409),
        // The path now lands on an element that reads differently.
        (
            json!({"selector": h1, "style": {"color": "red"}, "expectTag": "h1", "expectText": "Coffee"}),
            409,
        ),
        (
            json!({"selector": h1, "style": {"color": "red"}, "expectTag": "p", "expectText": "Green tea"}),
            409,
        ),
        (json!({"selector": h1, "style": {"color": "red;x:y"}}), 400),
        (json!({"selector": h1}), 400),
    ] {
        let (status, body) = status_and_json(
            d.post(&edits, &json!({"file": "index.html", "edits": [edit]}))
                .await,
        )
        .await;
        assert_eq!(status, code, "{edit} → {body}");
    }
    assert_eq!(read(&d, &project, "index.html").await, before);

    // Paths go through the store's checks (M1): no escape, HTML only.
    write(&d, &project, "a.css", "p{}").await;
    for (file, code) in [
        ("../index.html", 400),
        ("/etc/hosts.html", 400),
        ("a.css", 400),
        ("missing.html", 404),
    ] {
        let (status, body) = status_and_json(
            d.post(
                &edits,
                &json!({"file": file, "edits": [{"selector": "h1", "style": {"color": "red"}}]}),
            )
            .await,
        )
        .await;
        assert_eq!(status, code, "{file} → {body}");
    }
    let (status, _) = status_and_json(
        d.post(&edits, &json!({"file": "index.html", "edits": []}))
            .await,
    )
    .await;
    assert_eq!(status, 400);
}

/// Mock claude that writes `index.html` through a Write tool call when the
/// prompt says `write`, and only talks otherwise.
fn writer_mock() -> String {
    format!(
        r#"{PROBES}
IFS= read -r line
case "$line" in *write*)
  printf '{{"type":"assistant","message":{{"id":"w","content":[{{"type":"tool_use","id":"t1","name":"Write","input":{{"file_path":"%s/index.html","content":"x"}}}}]}}}}\n' "$PWD"
  printf '<h1>Hi</h1>' > index.html
  printf '{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok"}}]}}}}\n'
;; esac
printf '{{"type":"assistant","message":{{"id":"m","content":[{{"type":"text","text":"done"}}]}}}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#
    )
}

#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn deliverable_after_a_run() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &writer_mock());
    let (project, conversation) = d.project().await;
    let run = |msg: &str| json!({"agentId": "claude", "projectId": project, "conversationId": conversation, "message": msg});

    let wrote = d.start(run("write the page")).await;
    assert_eq!(
        end_of(&d.events(&wrote.run_id, None).await)["status"],
        "succeeded"
    );
    d.settled_messages(&project, &conversation).await;
    let body = d
        .get_json(&format!("/api/runs/{}/deliverable", wrote.run_id))
        .await;
    assert_eq!(body["valid"], true, "{body}");
    assert_eq!(body["validation"], "valid");
    assert_eq!(body["entryFile"], "index.html");
    assert_eq!(body["artifactKind"], "html");

    let talked = d.start(run("just talk")).await;
    d.events(&talked.run_id, None).await;
    d.settled_messages(&project, &conversation).await;
    let body = d
        .get_json(&format!("/api/runs/{}/deliverable", talked.run_id))
        .await;
    assert_eq!(body["valid"], false);
    assert_eq!(body["validation"], "no_artifact");

    let res = d
        .http
        .get(format!("{}/api/runs/nope/deliverable", d.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 404);
}

fn deck(n: usize) -> String {
    let slides: Vec<String> = (1..=n)
        .map(|i| format!("<section class=\"slide\"><h1>S{i}</h1><p>0{i} / 0{n}</p></section>"))
        .collect();
    format!(
        "<!doctype html><html><body>\n{}\n</body></html>",
        slides.join("\n")
    )
}

fn order(html: &str) -> Vec<String> {
    html.split("<h1>")
        .skip(1)
        .map(|s| s.split("</h1>").next().unwrap().to_owned())
        .collect()
}

async fn slides_tag(d: &common::Daemon, project: &str, name: &str) -> (u64, String) {
    let res = d
        .http
        .get(format!("{}/api/projects/{project}/slides/{name}", d.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let etag = res.headers()["etag"].to_str().unwrap().to_owned();
    let body: Value = res.json().await.unwrap();
    let tag = body["tag"].as_str().unwrap().to_owned();
    assert_eq!(etag, format!("\"{tag}\""), "the ETag is the body's tag");
    (body["count"].as_u64().unwrap(), tag)
}

async fn move_slide(
    d: &common::Daemon,
    project: &str,
    if_match: Option<&str>,
    body: &Value,
) -> (u16, Value) {
    let mut req = d
        .http
        .post(format!("{}/api/projects/{project}/slides/move", d.base))
        .json(body);
    if let Some(tag) = if_match {
        req = req.header("if-match", format!("\"{tag}\""));
    }
    status_and_json(req.send().await.unwrap()).await
}

async fn version_count(d: &common::Daemon, project: &str, name: &str) -> usize {
    d.get_json(&format!("/api/projects/{project}/files/{name}/versions"))
        .await["versions"]
        .as_array()
        .unwrap()
        .len()
}

#[tokio::test]
async fn a_slide_moves_as_one_manual_version_over_the_source_it_was_read_from() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let (count, tag) = slides_tag(&d, &project, "deck.html").await;
    assert_eq!(count, 5);
    // Sent in another case, the file on disk is read (as the move writes it).
    assert_eq!(
        slides_tag(&d, &project, "DECK.html").await,
        (5, tag.clone())
    );
    let versions = version_count(&d, &project, "deck.html").await;

    // Slide 4 dragged to place 2.
    let req = json!({"file": "deck.html", "from": 3, "to": 1, "count": 5});
    let (status, body) = move_slide(&d, &project, Some(&tag), &req).await;
    assert_eq!(status, 200, "{body}");
    let now = read(&d, &project, "deck.html").await;
    assert_eq!(order(&now), ["S1", "S4", "S2", "S3", "S5"]);
    assert_eq!(body["version"]["source"], "manual");
    assert_eq!(body["version"]["label"], "Move slide 4 → 2");
    assert_eq!(body["numberingStale"], true, "slide 4 still reads 04 / 05");
    assert_eq!(
        version_count(&d, &project, "deck.html").await,
        versions + 1,
        "one version"
    );
    // The answer's tag is the file's now: the next move goes with it.
    let (_, tag_now) = slides_tag(&d, &project, "deck.html").await;
    assert_eq!(body["tag"], tag_now.as_str());

    // The tag it was read with is stale now: 412, nothing written.
    let (status, _) = move_slide(&d, &project, Some(&tag), &req).await;
    assert_eq!(status, 412);
    assert_eq!(read(&d, &project, "deck.html").await, now);

    // A label sent is kept.
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag_now),
        &json!({"file": "deck.html", "from": 0, "to": 4, "count": 5, "label": "Chuyển slide 1 → 5"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["version"]["label"], "Chuyển slide 1 → 5");
    assert_eq!(body["numberingStale"], true);
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S4", "S2", "S3", "S5", "S1"]
    );
}

#[tokio::test]
async fn a_move_out_of_range_or_over_a_changed_file_writes_nothing() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    write(&d, &project, "deck.html", &deck(3)).await;
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let before = read(&d, &project, "deck.html").await;
    let versions = version_count(&d, &project, "deck.html").await;
    let at = |from: u32, to: u32, count: u32| json!({"file": "deck.html", "from": from, "to": to, "count": count});

    // Out of range, or no move: 400.
    for req in [at(3, 0, 3), at(0, 3, 3), at(1, 1, 3)] {
        let (status, body) = move_slide(&d, &project, Some(&tag), &req).await;
        assert_eq!(status, 400, "{req} {body}");
    }
    // The preview showed another count than the source has (a script
    // makes slides): 409.
    let (status, _) = move_slide(&d, &project, Some(&tag), &at(0, 1, 2)).await;
    assert_eq!(status, 409);
    // No If-Match: 428.
    let (status, _) = move_slide(&d, &project, None, &at(0, 1, 3)).await;
    assert_eq!(status, 428);
    assert_eq!(read(&d, &project, "deck.html").await, before);
    assert_eq!(version_count(&d, &project, "deck.html").await, versions);

    // The agent wrote the file after the preview read it: 412.
    let changed = deck(3).replace("S2", "S2 by the agent");
    write(&d, &project, "deck.html", &changed).await;
    let (status, body) = move_slide(&d, &project, Some(&tag), &at(0, 1, 3)).await;
    assert_eq!(status, 412, "{body}");
    assert_eq!(read(&d, &project, "deck.html").await, changed);
    // Read again, it goes.
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, _) = move_slide(&d, &project, Some(&tag), &at(0, 1, 3)).await;
    assert_eq!(status, 200);
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S2 by the agent", "S1", "S3"]
    );
}

/// The speaker notes block of `html`, as written.
fn notes_block(html: &str) -> String {
    let start = html.find("id=\"speaker-notes\">").unwrap() + "id=\"speaker-notes\">".len();
    let end = start + html[start..].find("</script>").unwrap();
    html[start..end].to_owned()
}

#[tokio::test]
async fn speaker_notes_kept_as_json_move_with_their_slide() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    let with_notes = |json: &str| {
        deck(5).replace(
            "\n</body>",
            &format!(
                "\n<script type=\"application/json\" id=\"speaker-notes\">{json}</script>\n</body>"
            ),
        )
    };
    let cases = [
        // A plain array: slide 4's note goes with slide 4.
        (
            r#"["n1","n2","n3","n4","n5"]"#,
            3,
            1,
            r#"["n1","n4","n2","n3","n5"]"#,
        ),
        // `{"notes": [...]}`, other keys kept.
        (
            r#"{"notes":["n1","n2","n3","n4","n5"],"v":1}"#,
            3,
            1,
            r#"{"notes":["n1","n4","n2","n3","n5"],"v":1}"#,
        ),
        // Shorter than the deck: a slide past its end has no note to move.
        (r#"["n1","n2"]"#, 3, 1, r#"["n1","n2"]"#),
        // Its note goes; the place it lands is past the end: at the end.
        (r#"["n1","n2"]"#, 0, 4, r#"["n2","n1"]"#),
    ];
    for (i, (before, from, to, after)) in cases.into_iter().enumerate() {
        let name = format!("deck{i}.html");
        write(&d, &project, &name, &with_notes(before)).await;
        let (_, tag) = slides_tag(&d, &project, &name).await;
        let versions = version_count(&d, &project, &name).await;
        let (status, body) = move_slide(
            &d,
            &project,
            Some(&tag),
            &json!({"file": name, "from": from, "to": to, "count": 5}),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let now = read(&d, &project, &name).await;
        let notes: Value = serde_json::from_str(&notes_block(&now)).unwrap();
        let want: Value = serde_json::from_str(after).unwrap();
        assert_eq!(notes, want, "{before} moved {from} → {to}");
        assert_eq!(
            version_count(&d, &project, &name).await,
            versions + 1,
            "slides and notes in one version"
        );
    }
}

#[tokio::test]
async fn a_comment_on_a_moved_slide_follows_it() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let h1 = |n: u32| {
        format!("html > body:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)")
    };
    let add = |slide: u32, status: &str| {
        json!({
            "filePath": "deck.html",
            "selector": h1(slide + 1),
            "label": "h1",
            "text": format!("S{}", slide + 1),
            "slideIndex": slide,
            "note": format!("on S{}", slide + 1),
            "status": status,
        })
    };
    for (slide, status) in [(3, "attached"), (1, "open"), (4, "open"), (2, "resolved")] {
        let (code, body) = status_and_json(d.post(&comments, &add(slide, status)).await).await;
        assert_eq!(code, 200, "{body}");
    }
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 3, "to": 1, "count": 5}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let listed = d.get_json(&comments).await;
    let by_note = |note: &str| {
        listed["comments"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["note"] == note)
            .cloned()
            .unwrap()
    };
    // Slide 4 is at place 2 now (0-based 1); slide 2 moved down to 3; slide
    // 5 stays. The selector names the same h1 in the file as written.
    for (note, slide, nth) in [("on S4", 1, 2), ("on S2", 2, 3), ("on S5", 4, 5)] {
        let c = by_note(note);
        assert_eq!(c["slideIndex"], slide, "{note}: {c}");
        assert_eq!(c["selector"], h1(nth), "{note}: {c}");
    }
    // A resolved comment is history: left as it was.
    let done = by_note("on S3");
    assert_eq!(done["slideIndex"], 2);
    assert_eq!(done["selector"], h1(3));
    // The selector moved reads the heading the comment was made on.
    let now = read(&d, &project, "deck.html").await;
    assert_eq!(order(&now), ["S1", "S4", "S2", "S3", "S5"]);
}

/// The selector the bridge makes for slide `n`'s heading (1-based) in
/// [`deck`].
fn h1(n: u32) -> String {
    format!("html > body:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)")
}

/// [`deck`] with its slides in `order` (1-based numbers of the slides).
fn deck_in(n: usize, order: &[usize]) -> String {
    let slides: Vec<String> = order
        .iter()
        .map(|i| format!("<section class=\"slide\"><h1>S{i}</h1><p>0{i} / 0{n}</p></section>"))
        .collect();
    format!(
        "<!doctype html><html><body>\n{}\n</body></html>",
        slides.join("\n")
    )
}

/// An open comment on slide `slide` (0-based) of `deck.html`, on its heading.
async fn comment_on(d: &common::Daemon, comments: &str, slide: u32) {
    let body = json!({
        "filePath": "deck.html",
        "selector": h1(slide + 1),
        "label": "h1",
        "text": format!("S{}", slide + 1),
        "slideIndex": slide,
        "note": format!("on S{}", slide + 1),
        "status": "open",
    });
    let (code, body) = status_and_json(d.post(comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
}

async fn comment_by_note(d: &common::Daemon, comments: &str, note: &str) -> Value {
    let listed = d.get_json(comments).await;
    listed["comments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["note"] == note)
        .cloned()
        .unwrap()
}

#[tokio::test]
async fn restoring_the_version_before_a_move_puts_the_comments_back() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 3, "to": 1, "count": 5}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(
        (c["slideIndex"].clone(), c["selector"].clone()),
        (json!(1), json!(h1(2)))
    );

    // The move undone: the version before it restored.
    let before = body["previousVersionId"].as_str().unwrap();
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions/{before}/restore"),
            &json!({}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S1", "S2", "S3", "S4", "S5"]
    );
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 3, "{c}");
    assert_eq!(c["selector"], h1(4), "the heading of S4 again: {c}");
}

#[tokio::test]
async fn an_agent_turn_that_only_reorders_the_slides_takes_the_comments_along() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    comment_on(&d, &comments, 4).await;

    // The agent writes the file itself (its shell), then the app records the
    // turn's version.
    let path = d.data.join("projects").join(&project).join("deck.html");
    std::fs::write(&path, deck_in(5, &[1, 4, 2, 3, 5])).unwrap();
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions"),
            &json!({"source": "ai", "prompt": "put S4 second"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 1, "{c}");
    assert_eq!(c["selector"], h1(2), "{c}");
    let c = comment_by_note(&d, &comments, "on S5").await;
    assert_eq!(
        (c["slideIndex"].clone(), c["selector"].clone()),
        (json!(4), json!(h1(5)))
    );

    // Through `od files write` too: S4 back to place 4.
    write(&d, &project, "deck.html", &deck(5)).await;
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 3, "{c}");
    assert_eq!(c["selector"], h1(4), "{c}");

    // A file sent whole (multipart, as the app's Upload over it): S4 second.
    let b = "odslides";
    let body = format!(
        "--{b}\r\nContent-Disposition: form-data; name=\"name\"\r\n\r\ndeck.html\r\n\
         --{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"deck.html\"\r\n\
         Content-Type: text/html\r\n\r\n{}\r\n--{b}--\r\n",
        deck_in(5, &[1, 4, 2, 3, 5])
    );
    let res = d
        .http
        .post(format!("{}/api/projects/{project}/files", d.base))
        .header("content-type", format!("multipart/form-data; boundary={b}"))
        .body(body)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(
        (c["slideIndex"].clone(), c["selector"].clone()),
        (json!(1), json!(h1(2)))
    );
    write(&d, &project, "deck.html", &deck(5)).await;

    // A turn that changes another slide too: S4 reads as it did, and is
    // found where it went.
    let changed = deck_in(5, &[1, 4, 2, 3, 5]).replace("<h1>S2</h1>", "<h1>S2 new</h1>");
    write(&d, &project, "deck.html", &changed).await;
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 1, "{c}");
    assert_eq!(c["selector"], h1(2), "{c}");
    // One that changes S4 itself and adds a slide: where it went cannot
    // be told, and the comment stays a place on the page it was made on.
    let lost = deck_in(5, &[6, 1, 4, 2, 3, 5]).replace("<h1>S4</h1>", "<h1>S4 new</h1>");
    write(&d, &project, "deck.html", &lost).await;
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 1, "{c}");
    // The page it was made on back: it is found there again.
    write(&d, &project, "deck.html", &changed).await;
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 1, "{c}");
    assert_eq!(c["selector"], h1(2), "{c}");
    write(&d, &project, "deck.html", &deck(5)).await;
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 3, "{c}");
}

#[tokio::test]
async fn a_move_answers_where_the_drafts_anchors_go() {
    let d = daemon().await;
    let (project, _) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({
            "file": "deck.html", "from": 3, "to": 1, "count": 5,
            "anchors": [
                {"slide": 3, "selector": h1(4)},
                {"slide": 4, "selector": h1(5)},
                {"slide": 1, "selector": "[data-od-id=\"x\"]"},
            ],
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["anchors"],
        json!([
            {"slide": 1, "selector": h1(2)},
            {"slide": 4, "selector": h1(5)},
            {"slide": 2, "selector": "[data-od-id=\"x\"]"},
        ])
    );
}

#[tokio::test]
async fn a_selector_that_cannot_follow_its_slide_names_no_other_slide() {
    // Ten sections that are no slides between slides 2 and 3: the step
    // through slide 1 cannot be told once it moved to the end.
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let gaps = "<section class=\"gap\"><h1>gap</h1></section>".repeat(10);
    let html = format!(
        "<!doctype html><html><body>\n<section class=\"slide\"><h1>S1</h1></section>\
         <section class=\"slide\"><h1>S2</h1></section>{gaps}\
         <section class=\"slide\"><h1>S3</h1></section>\n</body></html>"
    );
    write(&d, &project, "deck.html", &html).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let body = json!({
        "filePath": "deck.html", "selector": h1(1), "label": "h1", "text": "S1",
        "slideIndex": 0, "note": "on S1", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 0, "to": 2, "count": 3}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let c = comment_by_note(&d, &comments, "on S1").await;
    assert_eq!(c["slideIndex"], 2, "{c}");
    // The old selector reads the heading of S2 now: not kept. Empty, the
    // comment shows its anchor lost, to be picked again.
    assert_eq!(c["selector"], "", "{c}");
}

#[tokio::test]
async fn a_move_follows_slides_alike_by_the_places_it_knows() {
    // Two dividers alike: which went where cannot be told from the pages,
    // but the move knows its places.
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let slide = |t: &str| format!("<section class=\"slide\"><h1>{t}</h1></section>");
    let html = format!(
        "<!doctype html><html><body>\n{}\n</body></html>",
        [slide("Divider"), slide("Divider"), slide("S3"), slide("S4")].join("\n")
    );
    write(&d, &project, "deck.html", &html).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let body = json!({
        "filePath": "deck.html", "selector": h1(4), "label": "h1", "text": "S4",
        "slideIndex": 3, "note": "on S4", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({
            "file": "deck.html", "from": 3, "to": 1, "count": 4,
            "anchors": [{"slide": 3, "selector": h1(4)}],
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["Divider", "S4", "Divider", "S3"]
    );
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 1, "{c}");
    assert_eq!(c["selector"], h1(2), "{c}");
    assert_eq!(body["anchors"], json!([{"slide": 1, "selector": h1(2)}]));
}

#[tokio::test]
async fn a_comment_holds_on_to_the_page_it_was_made_on() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    // A turn reorders the slides on disk, then is cancelled: no version.
    let path = d.data.join("projects").join(&project).join("deck.html");
    let reordered = deck_in(5, &[1, 4, 2, 3, 5]);
    std::fs::write(&path, &reordered).unwrap();
    // The user comments on S4 where it shows now: place 2.
    let body = json!({
        "filePath": "deck.html", "selector": h1(2), "label": "h1", "text": "S4",
        "slideIndex": 1, "note": "on S4", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    // The next turn only sets the page's language, and records its version.
    std::fs::write(&path, reordered.replace("<html>", "<html lang=\"en\">")).unwrap();
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions"),
            &json!({"source": "ai", "prompt": "set the language"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let c = comment_by_note(&d, &comments, "on S4").await;
    assert_eq!(c["slideIndex"], 1, "the slides did not move since: {c}");
    assert_eq!(c["selector"], h1(2), "{c}");
}

/// The id of the first version of `name`: the page as first written.
async fn first_version(d: &common::Daemon, project: &str, name: &str) -> String {
    d.get_json(&format!("/api/projects/{project}/files/{name}/versions"))
        .await["versions"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// An agent writes `deck.html` itself (its shell): the daemon does not see
/// it, and no version records it (a turn cancelled, or still running).
fn agent_writes(d: &common::Daemon, project: &str, html: &str) {
    let path = d.data.join("projects").join(project).join("deck.html");
    std::fs::write(path, html).unwrap();
}

async fn place_of(d: &common::Daemon, comments: &str, note: &str) -> (Value, Value) {
    let c = comment_by_note(d, comments, note).await;
    (c["slideIndex"].clone(), c["selector"].clone())
}

#[tokio::test]
async fn probe_restore_after_an_unrecorded_reorder() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    // A turn moves S4 up to place 2, then is cancelled: no version.
    agent_writes(&d, &project, &deck_in(5, &[1, 4, 2, 3, 5]));
    // The user restores the page as it was before that turn.
    let p0 = first_version(&d, &project, "deck.html").await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions/{p0}/restore"),
            &json!({}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S1", "S2", "S3", "S4", "S5"]
    );
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(3), json!(h1(4))),
        "the comment was made on that page: S4 is where it was"
    );
}

#[tokio::test]
async fn probe_older_comment_after_a_new_one_on_an_unrecorded_reorder() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    // A turn moves S4 up to place 2 on disk, no version yet.
    agent_writes(&d, &project, &deck_in(5, &[1, 4, 2, 3, 5]));
    // A second comment, on S5 as the page shows it now.
    comment_on(&d, &comments, 4).await;
    // The turn's version is recorded.
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions"),
            &json!({"source": "ai", "prompt": "put S4 second"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(1), json!(h1(2))),
        "the older comment goes with S4"
    );
    assert_eq!(
        place_of(&d, &comments, "on S5").await,
        (json!(4), json!(h1(5)))
    );
}

#[tokio::test]
async fn probe_move_with_two_alike_slides_after_an_unrecorded_reorder() {
    // Two dividers alike, and the page on disk is not the one the comment
    // was made on: the move's places are those of the page on disk.
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let slide = |t: &str| format!("<section class=\"slide\"><h1>{t}</h1></section>");
    let page = |titles: &[&str]| {
        let slides: Vec<String> = titles.iter().map(|t| slide(t)).collect();
        format!(
            "<!doctype html><html><body>\n{}\n</body></html>",
            slides.join("\n")
        )
    };
    write(&d, &project, "deck.html", &page(&["D", "D", "S3", "S4"])).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let body = json!({
        "filePath": "deck.html", "selector": h1(4), "label": "h1", "text": "S4",
        "slideIndex": 3, "note": "on S4", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    agent_writes(&d, &project, &page(&["S4", "D", "D", "S3"]));
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 0, "to": 3, "count": 4}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["D", "D", "S3", "S4"]
    );
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(3), json!(h1(4)))
    );
}

#[tokio::test]
async fn a_comment_on_one_of_two_slides_alike_follows_the_move() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let slide = |t: &str| format!("<section class=\"slide\"><h1>{t}</h1></section>");
    let html = format!(
        "<!doctype html><html><body>\n{}\n</body></html>",
        [slide("D"), slide("D"), slide("S3"), slide("S4")].join("\n")
    );
    write(&d, &project, "deck.html", &html).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let body = json!({
        "filePath": "deck.html", "selector": h1(1), "label": "h1", "text": "D",
        "slideIndex": 0, "note": "on the first D", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 0, "to": 3, "count": 4}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["D", "S3", "S4", "D"]
    );
    assert_eq!(
        place_of(&d, &comments, "on the first D").await,
        (json!(3), json!(h1(4))),
        "the move knows which D went where"
    );
}

#[tokio::test]
async fn a_move_over_a_page_written_outside_follows_each_comment_from_its_page() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(4)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    // A turn put S4 first on disk; the user then moves S1 to place 3.
    agent_writes(&d, &project, &deck_in(4, &[4, 1, 2, 3]));
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 1, "to": 2, "count": 4}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S4", "S2", "S1", "S3"]
    );
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(0), json!(h1(1))),
        "the move's places are those of the page on disk, not the comment's"
    );
}

#[tokio::test]
async fn od_files_write_after_an_agents_own_write_follows_from_the_page_commented() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    agent_writes(&d, &project, &deck_in(5, &[1, 4, 2, 3, 5]));
    // Then through `od files write`: S4 first.
    write(&d, &project, "deck.html", &deck_in(5, &[4, 1, 2, 3, 5])).await;
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(0), json!(h1(1)))
    );
}

#[tokio::test]
async fn the_comments_listed_show_where_their_slide_is_on_disk() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    // Written outside the daemon (an agent's shell, an editor): no write
    // the daemon saw, yet the pin shows where S4 is now.
    agent_writes(&d, &project, &deck_in(5, &[1, 4, 2, 3, 5]));
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(1), json!(h1(2)))
    );
    // And back.
    agent_writes(&d, &project, &deck(5));
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(3), json!(h1(4)))
    );
    // A slide added before it: S4 is found still.
    agent_writes(&d, &project, &deck_in(5, &[6, 1, 2, 3, 4, 5]));
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(4), json!(h1(5)))
    );
}

#[tokio::test]
async fn a_comment_made_on_an_older_page_lands_where_its_slide_is_now() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    // The preview shows this page when the user picks S4's heading.
    let (_, shown) = slides_tag(&d, &project, "deck.html").await;
    // Meanwhile a turn moves S4 up to place 2.
    agent_writes(&d, &project, &deck_in(5, &[1, 4, 2, 3, 5]));
    let body = json!({
        "filePath": "deck.html", "selector": h1(4), "label": "h1", "text": "S4",
        "slideIndex": 3, "note": "on S4", "status": "open", "pageTag": shown,
    });
    let (code, made) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{made}");
    assert_eq!(made["comment"]["slideIndex"], 1, "{made}");
    assert_eq!(made["comment"]["selector"], h1(2), "{made}");
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(1), json!(h1(2)))
    );
    // A tag of no page the history holds: the page on disk is taken.
    let body = json!({
        "filePath": "deck.html", "selector": h1(5), "label": "h1", "text": "S5",
        "slideIndex": 4, "note": "on S5", "status": "open", "pageTag": "f00d",
    });
    let (code, made) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{made}");
    assert_eq!(made["comment"]["slideIndex"], 4, "{made}");
}

#[tokio::test]
async fn a_source_edit_that_reorders_the_slides_takes_the_comments_along() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let slides = |order: &[usize]| {
        order
            .iter()
            .map(|i| format!("<section class=\"slide\"><h1>S{i}</h1></section>"))
            .collect::<String>()
    };
    let page = format!(
        "<!doctype html><html><body><main>{}</main></body></html>",
        slides(&[1, 2, 3])
    );
    let h = |n: u32| {
        format!(
            "html > body:nth-of-type(1) > main:nth-of-type(1) > section:nth-of-type({n}) > h1:nth-of-type(1)"
        )
    };
    write(&d, &project, "deck.html", &page).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let body = json!({
        "filePath": "deck.html", "selector": h(3), "label": "h1", "text": "S3",
        "slideIndex": 2, "note": "on S3", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    // Manual edit's Html tab on the wrapper: S3 first.
    let (status, body) = status_and_json(
        d.post(
            &format!("/api/projects/{project}/source-edits"),
            &json!({"file": "deck.html", "edits": [{
                "selector": "html > body:nth-of-type(1) > main:nth-of-type(1)",
                "outerHtml": format!("<main>{}</main>", slides(&[3, 1, 2])),
            }]}),
        )
        .await,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S3", "S1", "S2"]
    );
    assert_eq!(
        place_of(&d, &comments, "on S3").await,
        (json!(0), json!(h(1)))
    );
}

/// Mock claude that writes the page its prompt names (`first`, `second`,
/// `third`) through a Write tool call.
fn named_page_mock() -> String {
    let write = |name: &str| {
        format!(
            r#"  printf '{{"type":"assistant","message":{{"id":"w","content":[{{"type":"tool_use","id":"t1","name":"Write","input":{{"file_path":"%s/{name}","content":"x"}}}}]}}}}\n' "$PWD"
  printf '<h1>Hi</h1>' > {name}
  printf '{{"type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok"}}]}}}}\n'
"#
        )
    };
    format!(
        r#"{PROBES}
IFS= read -r line
case "$line" in
*first*)
{first};;
*second*)
{second};;
*third*)
{third};;
*other*)
{other};;
esac
printf '{{"type":"assistant","message":{{"id":"m","content":[{{"type":"text","text":"done"}}]}}}}\n'
printf '{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn"}}\n'
cat >/dev/null
"#,
        first = write("cafe.html"),
        second = write("cafe-v2.html"),
        third = write("cafe-v3.html"),
        other = write("other.html"),
    )
}

/// One turn of `named_page_mock` in a fresh daemon's project: the run's
/// deliverable once its message settled.
async fn turn(d: &common::Daemon, project: &str, conversation: &str, msg: &str) -> Value {
    let body = json!({"agentId": "claude", "projectId": project, "conversationId": conversation, "message": msg});
    let run = d.start(body).await;
    let end = end_of(&d.events(&run.run_id, None).await).clone();
    assert_eq!(end["status"], "succeeded", "{end}");
    d.settled_messages(project, conversation).await;
    d.get_json(&format!("/api/runs/{}/deliverable", run.run_id))
        .await
}

async fn set_metadata(d: &common::Daemon, project: &str, metadata: Value) {
    let res = d
        .http
        .patch(format!("{}/api/projects/{project}", d.base))
        .json(&json!({ "metadata": metadata }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
}

async fn metadata(d: &common::Daemon, project: &str) -> Value {
    d.get_json(&format!("/api/projects/{project}")).await["project"]["metadata"].clone()
}

/// Pages named after their content beside older ones (no `index.html`):
/// the run's page is the entry, kept as `entryFile`, and it follows the
/// page each later run writes (`cafe.html` → `cafe-v2.html`). An entry the
/// user set stays; once that file is gone, the page written next takes over.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn the_entry_follows_the_page_each_run_wrote() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &named_page_mock());
    let (project, conversation) = d.project().await;
    set_metadata(&d, &project, json!({ "kind": "prototype" })).await;
    write(&d, &project, "draft.html", "<p>draft</p>").await;
    write(&d, &project, "old-version.html", "<p>old</p>").await;
    let (p, c) = (project.as_str(), conversation.as_str());

    let body = turn(&d, p, c, "write the first page").await;
    assert_eq!(body["validation"], "valid", "{body}");
    assert_eq!(body["entryFile"], "cafe.html");
    assert_eq!(metadata(&d, p).await["entryFile"], "cafe.html");

    // The next version: the entry moves to it.
    let body = turn(&d, p, c, "write the second page").await;
    assert_eq!(body["entryFile"], "cafe-v2.html", "{body}");
    let meta = metadata(&d, p).await;
    assert_eq!(meta["entryFile"], "cafe-v2.html", "{meta}");

    // The user picks the entry: a later page does not move it.
    let mut picked = meta.clone();
    picked["entryFile"] = json!("cafe.html");
    set_metadata(&d, p, picked).await;
    let body = turn(&d, p, c, "write the third page").await;
    assert_eq!(body["validation"], "entry_not_touched", "{body}");
    assert_eq!(body["entryFile"], "cafe.html");
    assert_eq!(metadata(&d, p).await["entryFile"], "cafe.html");

    // That entry deleted outside Contour: the page written next takes over.
    let dir = d.data.join("projects").join(p);
    std::fs::remove_file(dir.join("cafe.html")).unwrap();
    let body = turn(&d, p, c, "write the other page").await;
    assert_eq!(body["validation"], "valid", "{body}");
    assert_eq!(body["entryFile"], "other.html");
    assert_eq!(metadata(&d, p).await["entryFile"], "other.html");
}

/// A run that did not deliver its entry keeps none: `index.html` was
/// there before and the run wrote another page.
#[cfg(unix)] // the mock agent is a `sh` script
#[tokio::test]
async fn a_run_that_left_its_entry_keeps_none() {
    let d = daemon().await;
    write_mock(&d.mocks, "claude", &named_page_mock());
    let (project, conversation) = d.project().await;
    set_metadata(&d, &project, json!({ "kind": "prototype" })).await;
    write(&d, &project, "index.html", "<p>home</p>").await;
    write(&d, &project, "old.html", "<p>old</p>").await;
    let body = turn(&d, &project, &conversation, "write the first page").await;
    assert_eq!(body["validation"], "entry_not_touched", "{body}");
    assert_eq!(body["entryFile"], "index.html");
    let meta = metadata(&d, &project).await;
    assert!(meta["entryFile"].is_null(), "{meta}");
    assert!(meta["entryPinned"].is_null(), "{meta}");
}

/// Reviewer probe (202300): a write adds one slide to a deck whose slides
/// read "NN / MM", so every slide's bytes change and the comment's slide
/// cannot be told from the page it was made on (`Lost`). The pin shows at
/// its place on the page the user sees; a move of that slide takes it.
#[tokio::test]
async fn probe_added_slide_renumbers_then_move() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(4)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 1).await;
    write(&d, &project, "deck.html", &deck(5)).await;
    assert_eq!(place_of(&d, &comments, "on S2").await.0, json!(1));
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 1, "to": 3, "count": 5}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S1", "S3", "S4", "S2", "S5"]
    );
    assert_eq!(
        place_of(&d, &comments, "on S2").await,
        (json!(3), json!(h1(4))),
        "the pin goes with S2"
    );
}

/// [`deck`] of 4 with S2 changed and a slide S9 added: the comment on S2
/// cannot be told on it from the page it was made on.
fn s2_changed_and_one_added() -> String {
    deck(4)
        .replace("<h1>S2</h1>", "<h1>S2</h1><p>bigger</p>")
        .replace(
            "\n</body>",
            "\n<section class=\"slide\"><h1>S9</h1></section>\n</body>",
        )
}

/// Reviewer probe (192956): the comment's slide changed in a write that
/// also added one; the user then moves the slide its pin shows on.
#[tokio::test]
async fn probe_lost_comment_then_move() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(4)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 1).await;
    write(&d, &project, "deck.html", &s2_changed_and_one_added()).await;
    assert_eq!(place_of(&d, &comments, "on S2").await.0, json!(1));
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 1, "to": 3, "count": 5}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S1", "S3", "S4", "S2", "S9"]
    );
    assert_eq!(
        place_of(&d, &comments, "on S2").await.0,
        json!(3),
        "the pin goes with the slide it was on"
    );
}

/// The page above with S2 (as changed) moved last, by an agent's shell.
fn s2_changed_moved_last() -> String {
    let s2 = "<section class=\"slide\"><h1>S2</h1><p>bigger</p><p>02 / 04</p></section>\n";
    let page = s2_changed_and_one_added();
    assert!(page.contains(s2));
    page.replace(s2, "")
        .replace("</body>", &format!("{}</body>", s2.trim_end()))
}

/// Reviewer probe (192956, case 2): after that, a turn moves S2 last and
/// the app records its version.
#[tokio::test]
async fn probe_lost_comment_then_agent_reorder() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(4)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 1).await;
    write(&d, &project, "deck.html", &s2_changed_and_one_added()).await;
    agent_writes(&d, &project, &s2_changed_moved_last());
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S1", "S3", "S4", "S9", "S2"]
    );
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions"),
            &json!({"source": "ai", "prompt": "S2 last"}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        place_of(&d, &comments, "on S2").await,
        (json!(4), json!(h1(5))),
        "the pin goes with S2"
    );
}

/// The same reorder read before any version: the list shows the pin
/// where S2 is on disk.
#[tokio::test]
async fn the_list_follows_a_lost_comment_reordered_outside() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(4)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 1).await;
    write(&d, &project, "deck.html", &s2_changed_and_one_added()).await;
    agent_writes(&d, &project, &s2_changed_moved_last());
    assert_eq!(
        place_of(&d, &comments, "on S2").await,
        (json!(4), json!(h1(5)))
    );
}

/// A comment lost by a write that added a slide is found again on the page
/// it was made on, restored.
#[tokio::test]
async fn a_lost_comment_is_found_again_when_its_page_is_restored() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(4)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    // S4 changed and a slide added before it: where it is cannot be told.
    let lost = deck_in(4, &[5, 1, 2, 3, 4]).replace("<h1>S4</h1>", "<h1>S4 new</h1>");
    write(&d, &project, "deck.html", &lost).await;
    assert_eq!(place_of(&d, &comments, "on S4").await.0, json!(3));
    let p0 = first_version(&d, &project, "deck.html").await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions/{p0}/restore"),
            &json!({}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(3), json!(h1(4))),
        "on S4 of the page restored"
    );
}

/// A comment lost on one of two slides alike (a slide added: which divider
/// it is cannot be told), then that slide moved: the move's places take it.
#[tokio::test]
async fn a_lost_comment_on_one_of_two_slides_alike_follows_the_move() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    let slide = |t: &str| format!("<section class=\"slide\"><h1>{t}</h1></section>");
    let page = |titles: &[&str]| {
        let slides: Vec<String> = titles.iter().map(|t| slide(t)).collect();
        format!(
            "<!doctype html><html><body>\n{}\n</body></html>",
            slides.join("\n")
        )
    };
    write(&d, &project, "deck.html", &page(&["D", "D", "S3"])).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let body = json!({
        "filePath": "deck.html", "selector": h1(2), "label": "h1", "text": "D",
        "slideIndex": 1, "note": "on the second D", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    write(&d, &project, "deck.html", &page(&["D", "D", "S3", "S4"])).await;
    assert_eq!(place_of(&d, &comments, "on the second D").await.0, json!(1));
    let (_, tag) = slides_tag(&d, &project, "deck.html").await;
    let (status, body) = move_slide(
        &d,
        &project,
        Some(&tag),
        &json!({"file": "deck.html", "from": 1, "to": 3, "count": 4}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["D", "S3", "S4", "D"]
    );
    assert_eq!(
        place_of(&d, &comments, "on the second D").await,
        (json!(3), json!(h1(4)))
    );
}

fn titled(titles: &[&str]) -> String {
    let slides: Vec<String> = titles
        .iter()
        .map(|t| format!("<section class=\"slide\"><h1>{t}</h1></section>"))
        .collect();
    format!(
        "<!doctype html><html><body>\n{}\n</body></html>",
        slides.join("\n")
    )
}

async fn restore_first(d: &common::Daemon, project: &str) {
    let p0 = first_version(d, project, "deck.html").await;
    let res = d
        .post(
            &format!("/api/projects/{project}/files/deck.html/versions/{p0}/restore"),
            &json!({}),
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
}

#[tokio::test]
async fn a_comment_edited_after_a_reorder_outside_is_found_again_on_restore() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &titled(&["A", "B", "C"])).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    let body = json!({
        "filePath": "deck.html", "selector": h1(3), "label": "h1", "text": "C",
        "slideIndex": 2, "note": "on C", "status": "open",
    });
    let (code, body) = status_and_json(d.post(&comments, &body).await).await;
    assert_eq!(code, 200, "{body}");
    // The agent's shell puts C first: the pin shows on C at 0.
    agent_writes(&d, &project, &titled(&["C", "A", "B"]));
    assert_eq!(place_of(&d, &comments, "on C").await.0, json!(0));
    // `od files write` edits C and adds a slide: C is lost, B is not it.
    write(
        &d,
        &project,
        "deck.html",
        &titled(&["C new", "A", "B", "X"]),
    )
    .await;
    restore_first(&d, &project).await;
    assert_eq!(
        place_of(&d, &comments, "on C").await,
        (json!(2), json!(h1(3))),
        "restoring the page it was made on finds C"
    );
}

#[tokio::test]
async fn a_comment_on_a_slide_deleted_after_a_reorder_outside_is_found_on_restore() {
    let d = daemon().await;
    let (project, conversation) = d.project().await;
    write(&d, &project, "deck.html", &deck(5)).await;
    let comments = format!("/api/projects/{project}/conversations/{conversation}/comments");
    comment_on(&d, &comments, 3).await;
    // The agent's shell puts S4 first: no version.
    agent_writes(&d, &project, &deck_in(5, &[4, 1, 2, 3, 5]));
    // `od files write` drops S4.
    write(&d, &project, "deck.html", &deck_in(5, &[1, 2, 3, 5])).await;
    restore_first(&d, &project).await;
    assert_eq!(
        order(&read(&d, &project, "deck.html").await),
        ["S1", "S2", "S3", "S4", "S5"]
    );
    assert_eq!(
        place_of(&d, &comments, "on S4").await,
        (json!(3), json!(h1(4))),
        "the comment's slide S4 is back: the comment is on it"
    );
}
