//! Integration tests for review pages, loopback carrier, and `lf page`.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::process::{Command, Stdio};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use loopflow::server::wire::{
    ClientIdentity, ClientMessage, Hello, ServerMessage, MIN_REVISION, REVISION,
};
use loopflow_definitions::builtins::PAGE_DEFAULT_THEME_CSS;
use loopflow_model::id::LfProcessId;
use loopflow_test_support::{MachineServer, TestRepo};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

fn lf_cmd(repo: &std::path::Path, home: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lf"));
    cmd.current_dir(repo)
        .env("LF_HOME", home)
        .env("HOME", home)
        .env_remove("LF_DESKTOP")
        .env_remove("LF_AGENT_CALLER")
        .env_remove("LF_TERMINAL_ID")
        .env_remove("LF_CAPTURE_KEY")
        .stdin(Stdio::null());
    cmd
}

fn install_fake_browser_opener(home: &std::path::Path) -> (String, std::path::PathBuf) {
    let fake_bin = home.join("fake-bin");
    fs::create_dir_all(&fake_bin).unwrap();
    let opener_marker = home.join("browser-opened");
    for opener in ["open", "xdg-open"] {
        let script = fake_bin.join(opener);
        fs::write(
            &script,
            format!("#!/bin/sh\necho \"$@\" > {}\n", opener_marker.display()),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    (
        format!("{}:/usr/bin:/bin", fake_bin.display()),
        opener_marker,
    )
}

type PageSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_page(url: &reqwest::Url) -> PageSocket {
    let token = url.path_segments().unwrap().next().unwrap();
    let port = url.port().unwrap();
    let mut req = format!("ws://127.0.0.1:{port}/{token}/machine")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        "origin",
        url.origin().ascii_serialization().parse().unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let hello = ClientMessage::Hello(Hello {
        revision: REVISION,
        min_revision: REVISION,
        client: ClientIdentity {
            kind: "page".into(),
            platform: "browser".into(),
            name: "review-page".into(),
            version: "1".into(),
        },
    });
    assert!(matches!(
        page_exchange(&mut ws, hello).await,
        ServerMessage::Welcome(_)
    ));
    ws
}

async fn page_exchange(ws: &mut PageSocket, request: impl serde::Serialize) -> ServerMessage {
    let text = serde_json::to_string(&request).unwrap();
    ws.send(Message::Text(text.into())).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let Message::Text(text) = reply else {
        panic!("expected a text frame, got {reply:?}");
    };
    serde_json::from_str(&text).unwrap()
}

fn page_stamp(html: &str) -> serde_json::Value {
    let (_, rest) = html.split_once(r#"id="lf-page">"#).unwrap();
    let (stamp, _) = rest.split_once("</script>").unwrap();
    serde_json::from_str(stamp).unwrap()
}

#[tokio::test]
async fn repository_page_memory() {
    use crate::isolated_lf::isolated_read;
    use loopflow_execution::ops::work;
    use loopflow_model::id::WorkId;
    use loopflow_model::plan::PlanField;
    use loopflow_storage::sqlite::plan_carriers::PERSONAL_CHANNEL;
    use serde_json::{json, Value};

    let repo = TestRepo::new();
    let other = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let run = |args: &[&str]| isolated_read(repo.path(), home.path(), args, None);
    run(&["work", "create", "--name", "parent"]);
    isolated_read(
        other.path(),
        home.path(),
        &["work", "create", "--name", "elsewhere"],
        None,
    );
    let foreign = isolated_read(
        other.path(),
        home.path(),
        &["memory", "add", "--repository", "Foreign"],
        None,
    );
    let store =
        loopflow_execution::store::opening::open_ephemeral(&home.path().join("loopflow.db"))
            .unwrap();
    let channel = repo.path().canonicalize().unwrap().display().to_string();
    let second = other.path().canonicalize().unwrap().display().to_string();
    let root = WorkId::from(store.repository_id(&channel).unwrap().unwrap());
    let parent = store.work_at(&channel, "parent").unwrap().unwrap().id;
    let child = work::create(
        &store,
        &[
            PlanField::Parent(Some(parent.clone())),
            PlanField::Title(Some("Child".into())),
        ],
    )
    .unwrap()
    .id;
    let local = work::add_memory(&store, &child, "Local", "fixture").unwrap();
    let personal =
        work::add_memory(&store, &WorkId::personal_root(), "Private", "fixture").unwrap();
    let private = || {
        store
            .show_memory(PERSONAL_CHANNEL, personal.as_str())
            .unwrap()
    };
    let original = private();
    let outside = store.show_memory(&second, foreign.trim()).unwrap();

    // "mem_" matches one note in each channel until the declared add runs.
    let edit = |id: &str, body: &str| json!({"kind":"memory.edit","id":id,"body":body});
    let promote = |id: &str| json!({"kind":"memory.promote","id":id,"target":null});
    let retire = |id: &str| json!({"kind":"memory.retire","id":id});
    let edits = [
        (edit("mem_", "Revised"), &child),
        (
            json!({"kind":"memory.promote","id":local,"target":"parent"}),
            &parent,
        ),
        (promote(local.as_str()), &root),
    ];
    let add = json!({"kind":"memory.add","work_id":"parent","body":"New"});
    let missing = "No memory entry";
    let refused = [
        (retire("mem_"), "ambiguous"),
        (edit(local.as_str(), "Retired"), "is retired"),
        (edit("", "Empty"), "Supply a memory ID"),
        (edit(personal.as_str(), "Wrong owner"), missing),
        (promote(personal.as_str()), missing),
        (retire(personal.as_str()), missing),
        (retire(outside.id.as_str()), missing),
        (edit("mem_unknown", "Missing"), missing),
    ];
    let retire_local = retire(local.as_str());
    let foreign_actions = [&original.owner, &outside.owner].map(|owner| {
        [
            json!({"kind":"memory.add","work_id":owner,"body":"Outside"}),
            json!({"kind":"memory.promote","id":local,"target":owner}),
        ]
    });
    for action in [
        json!({"kind":"memory.add","work_id":"missing","body":"Outside"}),
        json!({"kind":"memory.promote","id":local,"target":"elsewhere"}),
    ] {
        fs::write(
            repo.path().join("invalid.page.html"),
            format!("<button data-lf='{action}'>Save</button>"),
        )
        .unwrap();
        let output = lf_cmd(repo.path(), home.path())
            .args(["page", "build", "invalid.page.html", "--base", "HEAD"])
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains("names no Work here"),
            "{error}"
        );
    }
    let source: String = foreign_actions
        .iter()
        .flatten()
        .chain(edits.iter().map(|(action, _)| action))
        .chain([&add, &retire_local, &retire_local])
        .chain(refused.iter().map(|(action, _)| action))
        .map(|action| format!("<button data-lf='{action}'>Save</button>"))
        .collect();
    fs::write(repo.path().join("memory.page.html"), source).unwrap();
    run(&["page", "build", "memory.page.html", "--base", "HEAD"]);
    let url = run(&["page", "show", "memory.html", "--print"]);
    let html = fs::read_to_string(repo.path().join("memory.html")).unwrap();
    let stamp = page_stamp(&html);
    let mut ws = connect_page(&reqwest::Url::parse(url.trim()).unwrap()).await;
    assert!(stamp.get("directory").is_none());
    let mut operations = stamp["operations"].as_array().unwrap().iter().enumerate();
    let mut send = async |expected: &Value| {
        let (index, operation) = operations.next().unwrap();
        let mut stamped = expected.clone();
        stamped["repository"] = json!(root);
        for field in ["work_id", "target"] {
            if stamped[field] == "parent" {
                stamped[field] = json!(parent);
            }
        }
        assert_eq!(*operation, stamped);
        let request = json!({"type":"request", "id":format!("save-{index}"), "operation":operation,
            "idempotency_key":format!("page-memory-{index}")});
        page_exchange(&mut ws, request).await
    };
    let saved = |reply| {
        let ServerMessage::Response { result, .. } = reply else {
            panic!("expected a saved note, got {reply:?}");
        };
        let id = result["id"].as_str().unwrap();
        let note = store.show_memory(&channel, id).unwrap();
        assert_eq!(note.id.as_str(), id);
        note
    };
    let revision = store.planning_revision().unwrap();
    for action in foreign_actions.iter().flatten() {
        let reply = send(action).await;
        assert!(
            matches!(
                reply,
                ServerMessage::Error {
                    code: loopflow_execution::engine::ErrorCode::Invalid,
                    ..
                }
            ),
            "{action}: {reply:?}"
        );
    }
    assert_eq!(store.planning_revision().unwrap(), revision);
    for (action, owner) in edits {
        let note = saved(send(&action).await);
        assert_eq!(note.id, local);
        assert_eq!(&note.owner, owner);
        assert_eq!(note.body, "Revised");
        assert_eq!(note.retired_at, None);
    }
    let added = saved(send(&add).await);
    assert_eq!(added.owner, parent);
    assert_eq!(added.body, "New");
    assert_eq!(added.retired_at, None);
    let retired = saved(send(&retire_local).await);
    assert_eq!(retired.id, local);
    assert!(retired.retired_at.is_some());

    let notes = || {
        [&channel[..], &second, PERSONAL_CHANNEL]
            .map(|repo| store.repository_memory(repo, None, true).unwrap())
    };
    let before = notes();
    let revision = store.planning_revision().unwrap();
    // A second retirement with a new request key is a successful no-op.
    assert_eq!(saved(send(&retire_local).await), retired);
    let mut missing_message = None;
    for (action, expected) in refused {
        let reply = send(&action).await;
        let ServerMessage::Error {
            code,
            sentence: Some(message),
            ..
        } = reply
        else {
            panic!("{action}: {reply:?}")
        };
        assert_ne!(
            code,
            loopflow_execution::engine::ErrorCode::OutcomeUnknown,
            "{action}"
        );
        assert!(message.contains(expected), "{action}: {message}");
        if expected == missing {
            let normalized = message.replace(action["id"].as_str().unwrap(), "<id>");
            assert_eq!(
                missing_message.get_or_insert(normalized.clone()),
                &normalized
            );
        }
    }
    assert_eq!(store.planning_revision().unwrap(), revision);
    assert_eq!(notes(), before);
    assert_eq!(private(), original);
    assert_eq!(store.show_memory(&second, foreign.trim()).unwrap(), outside);
    run(&["memory", "edit", personal.as_str(), "CLI revision"]);
    assert_eq!(private().body, "CLI revision");
}

fn capture_png() -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
    ).unwrap()
}

#[test]
fn page_build_escapes_the_heading_once_in_the_document_title() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir().unwrap();
    repo.create_file(
        "demo.page.html",
        "<!-- <h1>Draft</h1> --><template><h1>Example</h1></template>
<h1>A &amp;\n <em>B</em> &#x2192; &lt;/title&gt;</h1>",
    );
    let result = lf_cmd(repo.path(), home.path())
        .args(["page", "build", "demo.page.html", "--base", "HEAD"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let html = fs::read_to_string(repo.path().join("demo.html")).unwrap();
    assert!(html.contains("<title>A &amp; B → &lt;/title&gt;</title>"));
}

#[test]
fn page_build_no_retain_keeps_the_catalog_live() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let run = |args: &[&str]| {
        let result = lf_cmd(repo.path(), home.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    for (name, opt_out) in [("qa", false), ("screenshots/catalog/index", true)] {
        let source = format!(".lf/scratch/{name}.page.html");
        let page = format!(".lf/scratch/{name}.html");
        repo.create_file(&source, "<h1>Review</h1>");
        let mut args = vec!["page", "build", &source, "--base", "HEAD"];
        if opt_out {
            args.push("--no-retain");
        }
        run(&args);
        let stamp = page_stamp(&fs::read_to_string(repo.path().join(&page)).unwrap());
        assert_eq!(
            stamp.get("retain"),
            opt_out.then_some(&serde_json::Value::Bool(false))
        );
        assert!(run(&["page", "show", &page, "--print"]).starts_with("http://127.0.0.1:"));
    }
}

#[test]
fn page_build_pins_images_and_rejects_unservable_sources() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let scratch = repo.path().join(".lf/scratch");
    fs::create_dir_all(&scratch).unwrap();
    let png = capture_png();
    let image = scratch.join("capture one.png");
    fs::write(&image, &png).unwrap();
    fs::write(repo.path().join("outside.png"), &png).unwrap();
    symlink("../../outside.png", scratch.join("escape.png")).unwrap();
    fs::write(scratch.join("bad.png"), &png[..24]).unwrap();
    fs::write(
        scratch.join("bad.jpg"),
        b"\xff\xd8\xff\xc0\x00\x07\x08\x00\x01\x00\x01",
    )
    .unwrap();
    fs::File::create(scratch.join("large.png"))
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    let build = |body: &str| {
        fs::write(
            scratch.join("demo.page.html"),
            format!("<h1>Review</h1>\n{body}"),
        )
        .unwrap();
        lf_cmd(repo.path(), home.path())
            .args([
                "page",
                "build",
                ".lf/scratch/demo.page.html",
                "--base",
                "HEAD",
            ])
            .output()
            .unwrap()
    };
    for src in [
        "",
        "missing.png",
        "../../outside.png",
        "escape.png",
        "bad.png",
        "bad.jpg",
        "large.png",
        "https://example.org/x",
        "//example.org/x",
        "file:///tmp/x",
        image.to_str().unwrap(),
    ] {
        let result = build(&format!(r#"<img src="{src}">"#));
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && error.contains("line 2: <img>"),
            "{src}: {error}"
        );
    }
    let alternate =
        build(r#"<picture><source srcset="elsewhere"><img src="capture%20one.png"></picture>"#);
    assert!(!alternate.status.success());
    assert!(String::from_utf8_lossy(&alternate.stderr).contains("srcset"));
    let body = r#"<img src="capture%20one.png" height="99" alt="Screenshot" SRC="unstamped.png">
<img src="capture%20one.png"/><template><img src="missing"></template><img src="data:image/png;base64,AA==">"#;
    let compile = || {
        let result = build(body);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let html = fs::read_to_string(scratch.join("demo.html")).unwrap();
        assert_eq!(
            html.matches(r#"width="1" height="1" data-lf-src="capture%20one.png""#)
                .count(),
            2
        );
        assert!(html.contains(r#"alt="Screenshot""#));
        assert!(!html.contains(r#"height="99""#));
        assert!(!html.contains("unstamped.png"));
        page_stamp(&html)
    };
    let stamp = compile();
    assert_eq!(
        stamp["images"],
        serde_json::json!([{
            "src":"capture%20one.png", "path":".lf/scratch/capture one.png",
            "sha256":"431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460",
            "width":1, "height":1, "mime":"image/png"
        }])
    );
    // A new capture with unchanged layout must invalidate saved page marks.
    use base64::Engine;
    let replacement = base64::engine::general_purpose::STANDARD.decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="
    ).unwrap();
    fs::write(image, replacement).unwrap();
    assert_ne!(compile()["build_id"], stamp["build_id"]);
}

#[test]
fn loopback_serves_page_enforces_admission_and_steers_task() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());

    // Create a Task in the test repo so `steer.send` has a real target.
    let created = lf_cmd(repo.path(), home.path())
        .args(["task", "create", "Review page steer target", "--json"])
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "task create failed: {}",
        String::from_utf8_lossy(&created.stderr)
    );
    let task_json: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let issue = task_json["task"]["identifier"]
        .as_str()
        .expect("task create JSON includes task.identifier")
        .to_owned();
    let task_id = task_json["task"]["id"]
        .as_str()
        .expect("task create JSON includes task.id")
        .to_owned();

    // Build a page with a dock target and a declared action.
    let scratch = repo.path().join("scratch");
    fs::create_dir_all(&scratch).unwrap();
    let captures = repo.path().join(".lf/scratch");
    fs::create_dir_all(&captures).unwrap();
    let capture = captures.join("preview.png");
    fs::write(&capture, capture_png()).unwrap();
    fs::write(captures.join("private.png"), capture_png()).unwrap();
    let page = scratch.join("ship-review.html");
    let source = scratch.join("ship-review.page.html");
    fs::write(&source, r#"<h1>Ship review</h1>
<img src="../.lf/scratch/preview.png">
<button data-lf='{"kind":"work.create","title":"Declared follow-up"}'>File follow-up</button>
<button data-lf='{"kind":"server.diagnostics"}'>Diagnostics</button>
<button data-lf='{"kind":"machines.state","status":null}'>Machines</button>
<button data-lf='{"kind":"session.attach","session_id":"session_fixture"}'>Terminal</button>
<button data-lf='{"kind":"request.upload","bytes":65536}'>Upload</button>
<button data-lf='{"kind":"config.set","destination":{"kind":"personal_global"},"key":"theme","value":"dark"}'>Config</button>
<button data-lf='{"kind":"work.create","parent_id":"repo_33333333333333333333333333333333","title":"Different repository"}'>Other repo</button>
<!-- <button data-lf='{"kind":"work.create","title":"Commented action"}'>Inert</button> -->
"#).unwrap();

    // Passing `.page.html` to `lf page show` exits non-zero naming `lf page build`.
    let rejected_source = lf_cmd(repo.path(), home.path())
        .args(["page", "show", "scratch/ship-review.page.html", "--print"])
        .output()
        .unwrap();
    assert!(!rejected_source.status.success());
    let stderr = String::from_utf8_lossy(&rejected_source.stderr);
    assert!(
        stderr.contains("lf page build"),
        "expected build hint in stderr, got: {stderr}"
    );

    let built = lf_cmd(repo.path(), home.path())
        .args([
            "--work",
            &issue,
            "page",
            "build",
            "scratch/ship-review.page.html",
            "--base",
            "HEAD",
        ])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let page_html = fs::read_to_string(&page).unwrap();
    let sibling = scratch.join("unrelated.html");
    fs::write(&sibling, "<h1>Unrelated</h1>").unwrap();
    symlink(&sibling, scratch.join("unrelated-link.html")).unwrap();

    // `lf page show --print` returns the loopback capability URL.
    let printed = lf_cmd(repo.path(), home.path())
        .args(["page", "show", "scratch/ship-review.html", "--print"])
        .output()
        .unwrap();
    assert!(
        printed.status.success(),
        "lf page show --print failed: {}",
        String::from_utf8_lossy(&printed.stderr)
    );
    let url = String::from_utf8(printed.stdout).unwrap().trim().to_owned();
    assert!(
        url.starts_with("http://127.0.0.1:"),
        "expected loopback URL, got: {url}"
    );

    // Headless `lf page show` (with LF_AGENT_CALLER and no viewer) prints the URL
    // without invoking the OS browser opener.
    let (test_path, opener_marker) = install_fake_browser_opener(home.path());
    let caller = agent_caller("session_headless_test", LfProcessId::new());
    let headless = lf_cmd(repo.path(), home.path())
        .env("LF_AGENT_CALLER", caller)
        .env("PATH", &test_path)
        .args(["page", "show", "scratch/ship-review.html"])
        .output()
        .unwrap();
    assert!(
        headless.status.success(),
        "headless lf page show failed: {}",
        String::from_utf8_lossy(&headless.stderr)
    );
    let headless_url = String::from_utf8(headless.stdout)
        .unwrap()
        .trim()
        .to_owned();
    assert_ne!(headless_url, url);
    assert!(headless_url.ends_with("/scratch/ship-review.html"));
    assert!(
        !opener_marker.exists(),
        "headless lf page show must never invoke OS browser opener"
    );

    // The stamp is the page's own claim. Edited to name another repository's
    // Task, it is granted neither that Task's update nor a steer to it.
    let other = TestRepo::new();
    let foreign = lf_cmd(other.path(), home.path())
        .args(["task", "create", "Another repository's Task", "--json"])
        .output()
        .unwrap();
    assert!(
        foreign.status.success(),
        "{}",
        String::from_utf8_lossy(&foreign.stderr)
    );
    let foreign: serde_json::Value = serde_json::from_slice(&foreign.stdout).unwrap();
    let foreign_id = foreign["task"]["id"].as_str().unwrap();
    let foreign_repo = foreign["task"]["parent_id"].as_str().unwrap();
    let foreign_actions = [
        serde_json::json!({"kind":"memory.add","repository":foreign_repo,"work_id":foreign_id,"body":"Taken over"}),
        serde_json::json!({"kind": "work.update", "work_id": foreign_id, "notes": "Taken over", "rank": null}),
        serde_json::json!({"kind": "steer.send", "sender_session_id": null, "target": {"kind": "work", "work_id": foreign_id},
            "body": "note", "delivery": "immediate", "work_id": null, "machine": null}),
    ];
    let (head, rest) = page_html.split_once(r#"id="lf-page">"#).unwrap();
    let (stamp, tail) = rest.split_once("</script>").unwrap();
    let mut stamp: serde_json::Value = serde_json::from_str(stamp).unwrap();
    stamp["directory"] = serde_json::json!(other.path().canonicalize().unwrap());
    stamp["steer"] = serde_json::json!({"kind": "work", "work_id": foreign_id});
    stamp["operations"] = serde_json::json!(foreign_actions);
    fs::write(
        scratch.join("edited.html"),
        format!(r#"{head}id="lf-page">{stamp}</script>{tail}"#),
    )
    .unwrap();
    let edited = lf_cmd(repo.path(), home.path())
        .args(["page", "show", "scratch/edited.html", "--print"])
        .output()
        .unwrap();
    let edited = reqwest::Url::parse(String::from_utf8(edited.stdout).unwrap().trim()).unwrap();

    fs::write(scratch.join("plain.html"), "<p>Plain</p>").unwrap();
    let plain = lf_cmd(repo.path(), home.path())
        .args(["page", "show", "scratch/plain.html", "--print"])
        .output()
        .unwrap();
    let plain = reqwest::Url::parse(String::from_utf8(plain.stdout).unwrap().trim()).unwrap();

    // Parse port and token from `http://127.0.0.1:<port>/<token>/f/...`.
    let parsed_url = reqwest::Url::parse(&url).unwrap();
    let port = parsed_url.port().unwrap();
    let token = parsed_url
        .path_segments()
        .unwrap()
        .next()
        .unwrap()
        .to_owned();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let client = reqwest::Client::new();
        let response = client.get(&url).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let csp = response.headers()["content-security-policy"]
            .to_str()
            .unwrap();
        assert!(csp.contains("connect-src 'self'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains("form-action 'none'"));
        assert_eq!(
            response.headers().get("referrer-policy").unwrap(),
            "no-referrer"
        );
        assert_eq!(response.headers().get("cache-control").unwrap(), "no-store");
        assert_eq!(
            response.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        assert_eq!(response.text().await.unwrap(), page_html);
        let image_url = parsed_url.join("../.lf/scratch/preview.png").unwrap();
        let response = client.get(image_url.clone()).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "image/png");
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(response.bytes().await.unwrap(), capture_png());
        fs::write(&capture, b"changed after show").unwrap();
        for name in ["unrelated.html", "unrelated-link.html", "../.lf/scratch/private.png", "../.lf/scratch/preview.png"] {
            let sibling_url = parsed_url.join(name).unwrap();
            let response = client.get(sibling_url).send().await.unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
            assert!(response.text().await.unwrap().is_empty());
        }

        let origin = parsed_url.origin().ascii_serialization();
        let upload = |url: &reqwest::Url| {
            let grant = url.path_segments().unwrap().next().unwrap();
            client.post(format!("{origin}/{grant}/attachments?name=..%2Fpreview-marked"))
                .header("content-type", "image/png")
        };
        for request in [
            upload(&plain).header("origin", &origin),
            upload(&edited).header("origin", &origin),
            upload(&parsed_url),
            upload(&parsed_url).header("origin", "https://evil.example"),
            upload(&parsed_url).header("origin", &origin).header("host", "evil.example"),
            upload(&parsed_url.join("/wrong/f/page").unwrap()).header("origin", &origin),
        ] {
            let denied = request.body(capture_png()).send().await.unwrap();
            assert_eq!(denied.status(), 404);
            assert!(denied.headers().get("access-control-allow-origin").is_none());
            assert!(denied.bytes().await.unwrap().is_empty());
        }
        let unsupported = client.post(format!("{origin}/{token}/attachments?name=preview"))
            .header("origin", &origin)
            .header("content-type", "text/plain")
            .body(capture_png()).send().await.unwrap();
        assert_eq!(unsupported.status(), 415);
        let post = |body| upload(&parsed_url).header("origin", &origin).body(body).send();
        assert_eq!(post(b"plain".to_vec()).await.unwrap().status(), 400);
        let mut oversized = capture_png();
        oversized.resize(20 * 1024 * 1024 + 1, 0);
        assert_eq!(post(oversized).await.unwrap().status(), 413);
        assert!(!captures.join("attachments").exists());
        let response = post(capture_png()).await.unwrap();
        assert_eq!(response.status(), 200);
        let saved: serde_json::Value = response.json().await.unwrap();
        let path = std::path::Path::new(saved["path"].as_str().unwrap());
        assert_eq!(path.parent().unwrap(), captures.canonicalize().unwrap().join("attachments"));
        assert!(path.file_name().unwrap().to_str().unwrap().starts_with("preview-marked-"));
        assert_eq!(fs::read(path).unwrap(), capture_png());
        assert_eq!(saved["byte_count"], capture_png().len());

        // Admission checks: missing Origin, foreign Origin, wrong Host, wrong token → 404.
        let ws_url = format!("ws://127.0.0.1:{port}/{token}/machine");
        let good_origin = format!("http://127.0.0.1:{port}");
        for (target, origin, host_override) in [
            (ws_url.clone(), None, None),
            (ws_url.clone(), Some("https://evil.example"), None),
            (
                ws_url.clone(),
                Some(good_origin.as_str()),
                Some(format!("evil.test:{port}")),
            ),
            (
                format!("ws://127.0.0.1:{port}/bad-token/machine"),
                Some(good_origin.as_str()),
                None,
            ),
        ] {
            let mut req = target.into_client_request().unwrap();
            if let Some(origin) = origin {
                req.headers_mut().insert("origin", origin.parse().unwrap());
            }
            if let Some(host) = host_override {
                req.headers_mut().insert("host", host.parse().unwrap());
            }
            let err = tokio_tungstenite::connect_async(req).await.unwrap_err();
            let tokio_tungstenite::tungstenite::Error::Http(resp) = err else {
                panic!("expected HTTP rejection, got {err:?}");
            };
            assert_eq!(resp.status(), 404);
        }

        // Valid upgrade speaks Machine protocol (`client.kind = "page"`),
        // refuses `page.url` over loopback, and delivers `steer.send` with `delivery.sentence`.
        let mut ws = connect_page(&parsed_url).await;

        let request = |operation| serde_json::json!({
            "type": "request", "id": "page-action", "operation": operation,
            "idempotency_key": null,
        });
        let stamp = page_stamp(&page_html);
        let repository_work = stamp["operations"][0]["parent_id"].as_str().unwrap().to_owned();
        let foreign = "repo_33333333333333333333333333333333";
        assert_eq!(stamp["operations"].as_array().unwrap().len(), 1, "{stamp}");
        let declared = |title, parent_id: &str, run| serde_json::json!({
            "kind": "work.create", "creation_id": "create-1", "parent_id": parent_id, "title": title,
            "request": null, "flow": null, "session_id": null, "run": run, "follows": null,
        });
        for denied in [
            request(serde_json::json!({"kind": "page.url", "path": page})),
            request(serde_json::json!({"kind": "server.diagnostics"})),
            request(serde_json::json!({"kind": "session.attach", "session_id": "session_fixture", "terminal_id": null, "work_id": null, "machine": null})),
            request(serde_json::json!({"kind": "request.upload", "bytes": 65536})),
            request(serde_json::json!({"kind": "config.set", "destination": {"kind": "personal_global"}, "key": "theme", "value": "dark"})),
            request(serde_json::json!({"kind": "steer.send", "sender_session_id": null, "target": {"kind": "work", "work_id": "task_00000000000040008000000000000001"},
                "body": "note", "delivery": "immediate", "work_id": null, "machine": null})),
            request(declared("Changed title", &repository_work, false)),
            request(declared("Commented action", &repository_work, false)),
            request(declared("Different repository", foreign, false)),
            request(serde_json::json!({"kind": "session.show", "session_id": "session_fixture", "work_id": null, "machine": null})),
            request(declared("Declared follow-up", &repository_work, true)),
            request(serde_json::json!({"kind": "performance.write", "change": declared("Declared follow-up", &repository_work, false)})),
            serde_json::json!({
                "type": "subscribe", "id": "page-action", "operation": {"kind": "machines.state", "status": null},
                "resume": null,
            }),
        ] {
            let reply = page_exchange(&mut ws, denied).await;
            assert!(matches!(
                &reply, ServerMessage::Error {
                    id: Some(id), code: loopflow_execution::engine::ErrorCode::Invalid, sentence: Some(message), ..
                } if id == "page-action" && message.contains("page grant")
            ), "{reply:?}");
        }

        let mut other_page = connect_page(&edited).await;
        for action in foreign_actions {
            let reply = page_exchange(&mut other_page, request(action)).await;
            assert!(
                matches!(&reply, ServerMessage::Error { sentence: Some(message), .. } if message.contains("page grant")),
                "{reply:?}"
            );
        }

        let create = request(declared("Declared follow-up", &repository_work, false));
        let reply = page_exchange(&mut ws, create).await;
        assert!(matches!(&reply, ServerMessage::Response { result, .. } if result["task"]["title"] == "Declared follow-up"), "{reply:?}");

        // `steer.send` saves the steer on the Task and returns `delivery.sentence`.
        let steer_msg = serde_json::json!({
            "type": "request",
            "id": "steer-1",
            "operation": {
                "kind": "steer.send", "sender_session_id": null,
                "target": {"kind": "work", "work_id": task_id},
                "delivery": "immediate",
                "work_id": null,
                "machine": null,
                "body": format!("{}\n\n(1) `scratch/ship-review.html` #1 [Cut] `preview.png` pin x 0.20 y 0.55", path.display())
            },
            "idempotency_key": "req-page-steer-1"
        });
        ws.send(Message::Text(steer_msg.to_string().into()))
            .await
            .unwrap();
        let steer_reply = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(text) = steer_reply else {
            panic!("expected response text frame");
        };
        let parsed: ServerMessage = serde_json::from_str(&text).unwrap();
        let ServerMessage::Response { id, result, .. } = parsed else {
            panic!("expected steer.send response, got: {parsed:?}");
        };
        assert_eq!(id, "steer-1");
        let sentence = result["delivery"]["sentence"]
            .as_str()
            .expect("steer.send returns delivery.sentence");
        assert!(!sentence.is_empty(), "delivery.sentence must be non-empty");
        // A different page cannot use this key to read the original page's
        // receipt, including after the answer expires.
        let database = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
        for expired in [false, true] {
            if expired {
                assert_eq!(database.execute("UPDATE command_answers SET answered_at=0 WHERE request_id='req-page-steer-1'", []).unwrap(), 1);
            }
            other_page.send(Message::Text(steer_msg.to_string().into())).await.unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(5), other_page.next())
                .await.unwrap().unwrap().unwrap();
            let reply: ServerMessage = serde_json::from_str(reply.to_text().unwrap()).unwrap();
            assert!(matches!(&reply, ServerMessage::Error { sentence: Some(message), .. } if message.contains("page grant")), "{reply:?}");
        }
        let _ = ws.close(None).await;
    });
}

#[test]
fn page_runtime_preserves_active_panels_on_anchor_hashchange() {
    run_page_runtime("tests/fixtures/page_panels.mjs");
}

#[test]
fn page_runtime_renders_retained_pages_as_records() {
    run_page_runtime("tests/fixtures/page_retained.mjs");
}

fn run_page_runtime(fixture: &str) {
    let status = Command::new("node")
        .arg(fixture)
        .arg("../loopflow-definitions/src/builtins/page/runtime.js")
        .status()
        .expect("run the Review page runtime in Node");
    assert!(status.success());
}

#[test]
fn page_build_compiles_map_with_live_file_panels() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let source = r#"<h1>Architecture</h1>
<lf-map>
  <lf-node key="work" title="Work">Contract</lf-node>
  <lf-node key="session" title="Session">Continuity</lf-node>
  <lf-node key="run" title="Run">Execution</lf-node>
  <lf-node key="config" title="Config">Settings</lf-node>
  <lf-tier>work session</lf-tier>
  <lf-tier>run config</lf-tier>
  <lf-edge from="work" to="config"/>
</lf-map>
<button data-show="node:work">Open contract</button>
<section data-panel="node:work"><lf-file path="work.rs" lines="1-1"/></section>
<section data-panel="node:session">Session</section>
<section data-panel="node:run">Run</section>
<section data-panel="node:config">Config</section>"#;
    fs::write(repo.path().join("work.rs"), "pub struct Work;\n").unwrap();
    let build = |source: &str| {
        let path = "architecture.page.html";
        fs::write(repo.path().join(path), source).unwrap();
        lf_cmd(repo.path(), home.path())
            .args(["page", "build", path, "--base", "HEAD"])
            .output()
            .unwrap()
    };

    let result = build(source);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let html = fs::read_to_string(repo.path().join("architecture.html")).unwrap();
    for expected in [
        PAGE_DEFAULT_THEME_CSS,
        "data-show=\"node:work\"",
        "data-lf-edges=",
        "pub struct Work;",
    ] {
        assert!(html.contains(expected), "compiled page omitted {expected}");
    }

    let crossed = source.replace(
        "</lf-map>",
        "  <lf-edge from=\"session\" to=\"run\"/>\n</lf-map>",
    );
    let result = build(&crossed);
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("work → config (line 9) crosses session → run (line 10). Reorder tier 2"),
        "{error}"
    );

    let dangling = source.replace("data-panel=\"node:run\"", "id=\"run\"");
    let result = build(&dangling);
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("line 5: <lf-node> data-show targets missing data-panel=\"node:run\""),
        "{error}"
    );
}

#[test]
fn page_build_compiles_tech_map_groups_and_topic_cross_links() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let base = repo.head_sha();
    repo.create_file("cli.rs", "pub fn status() {}\n");
    repo.create_file("api.rs", "pub fn read_status() {}\n");
    repo.stage_all();
    repo.commit("Expose status through the CLI and API");
    let head = repo.head_sha();
    let build = |name: &str, source: &str, base: &str| {
        let path = format!(".lf/scratch/{name}.page.html");
        repo.create_file(&path, source);
        let result = lf_cmd(repo.path(), home.path())
            .args(["page", "build", &path, "--base", base])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{path}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        fs::read_to_string(repo.path().join(format!(".lf/scratch/{name}.html"))).unwrap()
    };
    let assert_link = |from: &str, to: &str, file: &str, panel: &str| {
        assert!(from.contains(&format!(r#"href="{file}#{panel}""#)));
        assert!(to.contains(&format!(r#"data-panel="{panel}""#)));
    };
    // One tech-map page: an internal seam and a public surface as two map groups,
    // built against the base so a snapshot and a range share one path.
    let tech_map = format!(
        r#"<h1>Technical map at <code>{head}</code></h1>
<lf-map group="seams">
  <lf-node key="contract" title="Status contract" diff="added">Read boundary</lf-node>
  <lf-node key="store" title="Store">Persistence</lf-node>
  <lf-edge from="contract" to="store" diff="added"/>
  <lf-tier>contract</lf-tier>
  <lf-tier>store</lf-tier>
</lf-map>
<lf-map group="surface">
  <lf-node key="cli" title="CLI" kicker="1 command">Status command</lf-node>
  <lf-tier>cli</lf-tier>
</lf-map>
<section data-panel="seams:contract">
  <lf-file path="api.rs" lines="1-1" changes="inline"/>
  <ul class="lf-topic-links"><li><a href="tech-topics.html#topic:1">Status naming</a></li></ul>
</section>
<section data-panel="seams:store"><p>Persistence.</p></section>
<section data-panel="surface:cli">
  <lf-file path="cli.rs" lines="1-1"/>
  <ul class="lf-topic-links"><li><a href="tech-topics.html#topic:1">Status naming</a></li></ul>
</section>"#
    );
    let tech = build("tech-map", &tech_map, &base);
    assert!(tech.contains(r#"data-lf-diff="added""#));
    assert!(tech.contains(r#""diff""#));
    assert_eq!(tech.matches(r#"class="lf-map""#).count(), 2);
    assert!(!tech.contains("lens"));
    assert!(tech.contains(r#"class="lf-add lf-code-row""#));
    let snapshot = build("tech-map", &tech_map, &head);
    assert!(!snapshot.contains("lf-add lf-code-row"));
    assert!(!snapshot.contains("lf-del lf-code-row"));
    for html in [&tech, &snapshot] {
        assert!(html.contains(r#"data-panel="seams:contract""#));
        assert!(html.contains(r#"data-panel="surface:cli""#));
        assert!(html.contains("pub fn read_status() {}"));
    }
    let tech_topics = build(
        "tech-topics",
        r#"<div class="lf-rail-layout">
  <nav class="lf-rail-list"><button data-show="topic:1">1. Status naming</button></nav>
  <section class="lf-pane" data-panel="topic:1">
    <a href="tech-map.html#seams:contract">Status contract</a>
    <lf-file path="cli.rs" lines="1-1"/>
    <lf-diff path="api.rs"/>
    <div class="lf-perspectives">Grammarian: both names describe one concept.</div>
    <div data-choice="status"><button data-value="align">Align the verbs</button></div>
    <div data-question="compatibility"><textarea></textarea></div>
  </section>
</div>"#,
        &base,
    );
    assert!(tech_topics.contains("pub fn read_status() {}"));
    assert_link(&tech, &tech_topics, "tech-topics.html", "topic:1");
    assert_link(&tech_topics, &tech, "tech-map.html", "seams:contract");
}

#[test]
fn page_build_shows_a_file_as_it_was_at_the_base() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    repo.create_file("old.rs", "pub struct Old;\npub fn old() {}\n");
    repo.create_file("kept.rs", "pub struct Before;\n");
    repo.stage_all();
    repo.commit("Add the earlier concept");
    let base = repo.head_sha();
    fs::remove_file(repo.path().join("old.rs")).unwrap();
    repo.create_file("kept.rs", "pub struct After;\n");
    repo.stage_all();
    repo.commit("Replace the earlier concept");
    let build = |body: &str| {
        repo.create_file(".lf/scratch/m.page.html", body);
        lf_cmd(repo.path(), home.path())
            .args(["page", "build", ".lf/scratch/m.page.html", "--base", &base])
            .output()
            .unwrap()
    };

    let result = build(
        r#"<h1>M</h1>
<lf-component name="before-after">
  <div slot="before"><lf-file rev="base" path="old.rs" lines="1-1"/></div>
  <div slot="after"><lf-file path="kept.rs"/></div>
</lf-component>
<lf-file rev="base" path="kept.rs"/>"#,
    );
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let html = fs::read_to_string(repo.path().join(".lf/scratch/m.html")).unwrap();
    assert!(html.contains("pub struct Old;"));
    assert!(
        !html.contains("pub fn old()"),
        "lines=1-1 slices the base file"
    );
    assert!(html.contains("pub struct Before;") && html.contains("pub struct After;"));
    assert!(
        html.contains(r#"data-old-line="1""#),
        "base rows carry old-side numbers"
    );
    for header in [
        "old.rs</span><span class=\"lf-codeblock-range\">:1 at base<",
        "kept.rs</span><span class=\"lf-codeblock-range\"> at base<",
    ] {
        assert!(html.contains(header), "missing {header}");
    }
    assert!(
        html.contains(r#"<tr class="lf-code-row" data-line="1">"#),
        "the working-tree block keeps data-line"
    );

    for (body, expected) in [
        (
            "<lf-file rev=\"head\" path=\"kept.rs\"/>",
            "line 1: <lf-file rev=\"head\"> is invalid",
        ),
        (
            "<lf-file rev=\"base\" changes=\"inline\" path=\"kept.rs\"/>",
            "line 1: <lf-file rev=\"base\"> cannot combine",
        ),
        (
            "<lf-file rev=\"base\" path=\"new.rs\"/>",
            "line 1: <lf-file path=\"new.rs\" rev=\"base\"> does not exist at base",
        ),
    ] {
        let result = build(body);
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn page_build_marks_changes_without_a_local_default_branch_and_refuses_a_non_commit_base() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .current_dir(repo.path())
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    git(&["checkout", "-q", "-b", "feature"]);
    git(&["branch", "-q", "-D", "main"]);
    repo.create_file("new.rs", "pub struct New;\n");
    repo.stage_all();
    repo.commit("Add a contract");
    repo.create_file(
        ".lf/scratch/m.page.html",
        "<h1>M</h1><lf-file path=\"new.rs\" changes=\"inline\"/>",
    );
    let build = |extra: &[&str]| {
        lf_cmd(repo.path(), home.path())
            .args(["page", "build", ".lf/scratch/m.page.html"])
            .args(extra)
            .output()
            .unwrap()
    };

    let result = build(&[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let html = fs::read_to_string(repo.path().join(".lf/scratch/m.html")).unwrap();
    assert!(
        html.contains("lf-add lf-code-row"),
        "the branch's line is marked"
    );

    let written = home.path().join("written");
    let result = build(&[&format!("--base=--output={}", written.display())]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("is not a commit"));
    assert!(!written.exists());
}

#[test]
fn page_build_rejects_duplicate_control_references() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let output = repo.path().join("review.html");
    let build = |source| {
        fs::write(repo.path().join("review.page.html"), source).unwrap();
        let result = lf_cmd(repo.path(), home.path())
            .args(["page", "build", "review.page.html", "--base", "HEAD"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        String::from_utf8(result.stderr).unwrap()
    };

    let error = build(
        r#"<h1>Retries</h1>
<div data-choice="a" data-label="Retry budget"><button>Yes</button></div>

<div data-question="q1" data-label="Retry   budget"><textarea></textarea></div>"#,
    );
    assert!(error.contains(r#"line 4: <div data-question="q1"> and line 2: <div data-choice="a"> both reply as "Retry budget""#), "{error}");
    assert!(!output.exists());

    fs::write(&output, "previous build").unwrap();
    let error = build(
        r#"<h1>Retries</h1>
<lf-component name="decision" id="f1" title="Retry budget" recommendation="Drop"></lf-component>
<lf-component name="decision" id="f1" title="Timeout" recommendation="Drop"></lf-component>"#,
    );
    assert!(error.contains(r#"line 3: <div data-choice="f1"> repeats the control on line 2: <div data-choice="f1">"#), "{error}");
    assert_eq!(fs::read_to_string(output).unwrap(), "previous build");
}

#[test]
fn page_build_checks_component_focus_bindings_at_original_source_lines() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let component = repo.path().join(".lf/components/pane");
    fs::create_dir_all(&component).unwrap();
    let template = component.join("template.html");
    let source = r#"<h1>Architecture</h1>
<lf-component name="pane" key="node:work">
  <slot name="unused"><button data-show="node:discarded">Discarded</button></slot>
  <button data-show="node:work">Show contract</button>
</lf-component>"#;
    fs::write(repo.path().join("architecture.page.html"), source).unwrap();
    let build = |template_text| {
        fs::write(&template, template_text).unwrap();
        lf_cmd(repo.path(), home.path())
            .args(["page", "build", "architecture.page.html", "--base", "HEAD"])
            .output()
            .unwrap()
    };

    let result = build("<section data-panel=\"{{key}}\"><slot></slot></section>");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let html = fs::read_to_string(repo.path().join("architecture.html")).unwrap();
    assert!(html.contains(r#"<section data-panel="node:work">"#));
    assert!(!html.contains("node:discarded"));

    let result = build("<article>\n<div>\n<slot></slot>\n</div>\n</article>");
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains(r#"line 4: <button> data-show targets missing data-panel="node:work""#),
        "{error}"
    );

    let result = build("<section data-panel=\"{{key}}\">\n<section data-panel=\"node:orphan\">\n<slot></slot></section>\n</section>");
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains(r#"line 2: <section> unreachable data-panel="node:orphan""#),
        "{error}"
    );
}

#[test]
fn page_build_expands_diffs_components_data_lf_and_rejects_broken_references() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();

    // Seed a tracked file, commit it, then modify it and create an untracked file.
    fs::write(
        repo.path().join("tracked.rs"),
        "fn main() {\n    let old = 1;\n}\n",
    )
    .unwrap();
    let add = Command::new("git")
        .current_dir(repo.path())
        .args(["add", "tracked.rs"])
        .status()
        .unwrap();
    assert!(add.success());
    let commit = Command::new("git")
        .current_dir(repo.path())
        .args(["commit", "-m", "seed tracked file"])
        .status()
        .unwrap();
    assert!(commit.success());

    let head_sha = String::from_utf8(
        Command::new("git")
            .current_dir(repo.path())
            .args(["rev-parse", "--short=10", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();

    // Modify tracked.rs and add an untracked file.
    fs::write(
        repo.path().join("tracked.rs"),
        "fn main() {\n    let updated = 2;\n    let extra = 3;\n}\n",
    )
    .unwrap();
    fs::write(
        repo.path().join("new_file.rs"),
        "pub fn hello() -> &'static str {\n    \"hi\"\n}\n",
    )
    .unwrap();

    // Add a repository theme and a custom component override.
    fs::create_dir_all(repo.path().join(".lf/components/callout")).unwrap();
    let theme_override = ":root { --lf-text-selection-fill: #123456; }\n";
    fs::write(repo.path().join(".lf/theme.css"), theme_override).unwrap();
    fs::write(
        repo.path().join(".lf/components/callout/template.html"),
        "<aside class=\"custom-callout\"><strong>{{label}}</strong><slot></slot></aside>",
    )
    .unwrap();
    fs::write(
        repo.path().join(".lf/components/callout/style.css"),
        ".custom-callout { border-left: 2px solid var(--lf-accent); }",
    )
    .unwrap();

    // Bind a Task to this checkout so the stamp carries `work.kind = "task"`.
    let created = lf_cmd(repo.path(), home.path())
        .args(["task", "create", "Build page test", "--json"])
        .output()
        .unwrap();
    assert!(
        created.status.success(),
        "task create failed: {}",
        String::from_utf8_lossy(&created.stderr)
    );
    let task_json: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    let issue = task_json["task"]["identifier"].as_str().unwrap().to_owned();

    let scratch = repo.path().join(".lf/scratch");
    fs::create_dir_all(&scratch).unwrap();
    let source = scratch.join("ship-review.page.html");
    fs::write(
        &source,
        format!(
            r#"<h1>Retry budget</h1>
<p>Built on <code>{head_sha}</code> with a <code data-no-check>deadbeef12</code> literal.</p>

<lf-component name="callout" label="Invariant">
  <p>One write path.</p>
</lf-component>

<lf-diff path="tracked.rs">
  <lf-note old-line="2">Removed legacy constant.</lf-note>
  <lf-note line="3">Added extra counter.</lf-note>
</lf-diff>

<lf-diff path="new_file.rs"></lf-diff>

<lf-file path="tracked.rs" lines="1-2"></lf-file>

<lf-component name="decision" id="f1" title="Prune retry log" recommendation="File Task">
  <p>Rows grow unbounded on long Tasks.</p>
</lf-component>

<!-- <div data-choice="comment"><button>Ignore</button></div> -->
<template><div data-choice="inactive"><button>Ignore</button></div></template>
<div DATA-MULTISELECT=checks data-label="Checks &amp; receipts">
  <button data-value="Unit&#10;tests"><b>Unit</b> tests &gt; 0</button>
  <button>  Smoke &nbsp; test  </button>
  <button data-value="&lt;!--&lt;script test">HTML markers</button>
</div>
<div data-question="q1"><textarea></textarea></div>

<button data-lf='{{"kind":"work.create","title":"Prune retry log"}}'>File Task now</button>
"#
        ),
    )
    .unwrap();

    let output_path = scratch.join("ship-review.html");
    let outside = home.path().join("outside.txt");
    fs::write(&outside, "Unrelated file").unwrap();
    symlink(&outside, &output_path).unwrap();
    symlink(&outside, repo.path().join("outside-link.txt")).unwrap();

    let built = lf_cmd(repo.path(), home.path())
        .args([
            "--work",
            &issue,
            "page",
            "build",
            ".lf/scratch/ship-review.page.html",
            "--base",
            "HEAD",
        ])
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "lf page build failed: {}",
        String::from_utf8_lossy(&built.stderr)
    );

    assert!(output_path.is_file());
    assert!(Command::new("git")
        .current_dir(repo.path())
        .args(["check-ignore", "-q", ".lf/scratch/ship-review.html"])
        .status()
        .unwrap()
        .success());
    assert_eq!(fs::read_to_string(&outside).unwrap(), "Unrelated file");
    let html = fs::read_to_string(&output_path).unwrap();

    // Real diff lines (including untracked file `+` lines) and both line notes.
    assert!(
        html.contains("let updated = 2;"),
        "missing updated diff line"
    );
    assert!(html.contains("let old = 1;"), "missing deleted diff line");
    assert!(
        html.contains(r#"class="lf-add lf-code-row" data-line="2""#),
        "missing new-line metadata on diff row"
    );
    assert!(
        html.contains(r#"class="lf-del lf-code-row" data-old-line="2""#),
        "missing old-line metadata on deleted diff row"
    );
    assert!(
        html.contains(r#"<tr class="lf-code-row" data-line="1">"#),
        "missing line metadata on file row"
    );
    assert!(
        html.contains("Removed legacy constant."),
        "missing old-line note"
    );
    assert!(
        html.contains("Added extra counter."),
        "missing new-line note"
    );
    assert!(html.contains("Hide line notes"), "missing notes toggle");
    assert!(
        html.contains("pub fn hello()"),
        "missing untracked file diff"
    );

    // Theme, component override, and builtin decision component.
    assert!(html.contains(
        "::selection {\n  background: var(--lf-text-selection-fill);\n  color: var(--lf-text-selection-ink);"
    ));
    assert!(
        html.contains(&format!("{PAGE_DEFAULT_THEME_CSS}{theme_override}")),
        "expected .lf/theme.css after the built-in theme"
    );
    assert!(
        html.contains("custom-callout"),
        "missing repo component override"
    );
    assert!(
        html.contains("data-choice=\"f1\""),
        "missing builtin decision choice"
    );

    // Strict expanded `data-lf` operation JSON.
    assert!(
        html.contains("__LF_CREATION_ID__"),
        "missing creation_id sentinel"
    );
    assert!(
        html.contains("\"kind\":\"work.create\""),
        "missing work.create kind"
    );
    assert!(
        html.contains("\"run\":false"),
        "missing expanded run default"
    );

    // Work stamp (`work.kind = "task"` + `build_id`) and runtime script.
    let stamp_start = html
        .find(r#"<script type="application/json" id="lf-page">"#)
        .expect("missing stamp script");
    let stamp_json_start = stamp_start + r#"<script type="application/json" id="lf-page">"#.len();
    let stamp_json_end = html[stamp_json_start..].find("</script>").unwrap() + stamp_json_start;
    let stamp_text = &html[stamp_json_start..stamp_json_end];
    assert!(!stamp_text.contains('<'));
    let stamp: serde_json::Value = serde_json::from_str(stamp_text).unwrap();
    assert_eq!(stamp["work"]["kind"], "task");
    assert_eq!(stamp["work"]["issue"], issue);
    assert_eq!(stamp["path"], ".lf/scratch/ship-review.html");
    assert_eq!(stamp["build_id"].as_str().unwrap().len(), 16);
    assert_eq!(stamp["protocol"]["revision"], REVISION);
    assert_eq!(stamp["protocol"]["min_revision"], MIN_REVISION);
    assert_eq!(stamp["operations"].as_array().unwrap().len(), 1);
    assert_eq!(stamp["operations"][0]["kind"], "work.create");
    assert_eq!(stamp["operations"][0]["title"], "Prune retry log");
    assert_eq!(stamp["operations"][0]["creation_id"], "__LF_CREATION_ID__");
    assert_eq!(
        stamp["controls"],
        serde_json::json!([
            {
                "kind": "choice",
                "id": "f1",
                "label": "Prune retry log",
                "reference": "`.lf/scratch/ship-review.html` § Prune retry log: ",
                "options": [
                    {"value": "Fix here", "label": "Fix here", "reply": "Fix here"},
                    {"value": "File Task", "label": "File Task", "reply": "File Task"},
                    {"value": "Drop", "label": "Drop", "reply": "Drop"}
                ]
            },
            {
                "kind": "multiselect",
                "id": "checks",
                "label": "Checks & receipts",
                "reference": "`.lf/scratch/ship-review.html` § Checks & receipts: ",
                "options": [
                    {"value": "Unit\ntests", "label": "Unit tests > 0", "reply": "Unit tests"},
                    {"value": "Smoke test", "label": "Smoke test", "reply": "Smoke test"},
                    {"value": "<!--<script test", "label": "HTML markers", "reply": "<!--<script test"}
                ]
            },
            {
                "kind": "question",
                "id": "q1",
                "label": "q1",
                "reference": "`.lf/scratch/ship-review.html` § q1: ",
                "options": []
            }
        ])
    );
    assert!(
        html.contains("window.__lfDesktopApplyState"),
        "missing runtime JS"
    );
    assert!(
        html.contains(":not(:has(> p:not(.lf-answer), > label, > h3, > h4, > legend))::before"),
        "data-label heading must remain visible alongside a recorded answer"
    );
    assert!(
        !html.contains("revision: 10"),
        "runtime must read protocol revision from stamp rather than hardcoding 10"
    );

    // Negative build checks: each fails non-zero naming element and line.
    for (name, body, expected_elem, expected_line) in [
        (
            "missing-path",
            "<h1>T</h1>\n<lf-file path=\"does/not/exist.rs\"></lf-file>\n",
            "lf-file",
            "line 2",
        ),
        (
            "external-file",
            "<h1>T</h1>\n<lf-file path=\"outside-link.txt\"></lf-file>\n",
            "lf-file",
            "line 2",
        ),
        (
            "unknown-sha",
            "<h1>T</h1>\n<p>See <code>0badc0ffee12</code></p>\n",
            "<code>",
            "line 2",
        ),
        (
            "invalid-op",
            "<h1>T</h1>\n<button data-lf='{\"kind\":\"work.create\",\"bogus\":true}'>Go</button>\n",
            "<button",
            "line 2",
        ),
        (
            "forbidden-script",
            "<h1>T</h1>\n\n<script>console.log(1)</script>\n",
            "<script>",
            "line 3",
        ),
    ] {
        let bad_path = scratch.join(format!("{name}.page.html"));
        fs::write(&bad_path, body).unwrap();
        let res = lf_cmd(repo.path(), home.path())
            .args([
                "page",
                "build",
                &format!(".lf/scratch/{name}.page.html"),
                "--base",
                "HEAD",
            ])
            .output()
            .unwrap();
        assert!(!res.status.success(), "{name} should have failed");
        let err = String::from_utf8_lossy(&res.stderr);
        assert!(
            err.contains(expected_elem) && err.contains(expected_line),
            "{name}: expected {expected_elem} and {expected_line}, got: {err}"
        );
    }
}

fn seed_session(
    home: &std::path::Path,
    cwd: &std::path::Path,
    id: &str,
    interactive: bool,
) -> String {
    let store = loopflow_execution::store::open_sqlite(&home.join("loopflow.db")).unwrap();
    loopflow_execution::store::sessions::create_session(
        &store,
        loopflow_execution::session::LfSession {
            captured: None,
            id: id.into(),
            artifact_key: None,
            caller_artifact_key: None,
            input_published: false,
            cwd: cwd.into(),
            skill: None,
            provider: Some("claude".into()),
            model: None,
            node: None,
            iterations: None,
            task_id: None,
            wave_id: None,
            graph_lf_process_id: None,
            bound_at: None,
            interactive,
            repo: None,
            title: id.into(),
            title_source: loopflow_execution::session::TitleSource::Generated,
            request: None,
            completed_at: None,
            created_at: 1,
        },
        None,
    )
    .unwrap();
    agent_caller(id, LfProcessId::new())
}

fn agent_caller(id: &str, origin_lf_process_id: LfProcessId) -> String {
    serde_json::to_string(&loopflow_storage::process::AgentCaller {
        session_id: id.into(),
        agent_process_id: None,
        origin_lf_process_id,
        trace_id: None,
    })
    .unwrap()
}

#[test]
fn page_open_routes_interactive_plain_terminal_to_browser_and_headless_worker_quietly() {
    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());

    let scratch = repo.path().join("scratch");
    fs::create_dir_all(&scratch).unwrap();
    fs::write(
        scratch.join("explore.html"),
        "<!doctype html><h1>Explore</h1>",
    )
    .unwrap();

    let (test_path, opener_marker) = install_fake_browser_opener(home.path());

    // Headless worker session (`interactive == false`) prints URL quietly even if LF_DESKTOP is set.
    let headless_caller = seed_session(home.path(), repo.path(), "session_headless_worker", false);
    let headless = lf_cmd(repo.path(), home.path())
        .env("LF_AGENT_CALLER", headless_caller)
        .env("LF_DESKTOP", "1")
        .env("PATH", &test_path)
        .args(["page", "show", "scratch/explore.html"])
        .output()
        .unwrap();
    assert!(
        headless.status.success(),
        "headless worker lf page show failed: {}",
        String::from_utf8_lossy(&headless.stderr)
    );
    let expected_url = String::from_utf8(headless.stdout)
        .unwrap()
        .trim()
        .to_owned();
    assert!(
        expected_url.starts_with("http://127.0.0.1:"),
        "expected loopback URL, got: {expected_url}"
    );
    assert!(
        !opener_marker.exists(),
        "headless worker must not invoke OS browser opener"
    );

    // Interactive plain-terminal session (`interactive == true`, no multiplexer viewed_placement)
    // opens the loopback URL in the browser and prints it.
    let interactive_caller = seed_session(
        home.path(),
        repo.path(),
        "session_interactive_plain_tty",
        true,
    );
    let interactive = lf_cmd(repo.path(), home.path())
        .env("LF_AGENT_CALLER", interactive_caller)
        .env("PATH", &test_path)
        .args(["page", "show", "scratch/explore.html"])
        .output()
        .unwrap();
    assert!(
        interactive.status.success(),
        "interactive plain-terminal lf page show failed: {}",
        String::from_utf8_lossy(&interactive.stderr)
    );
    let interactive_url = String::from_utf8(interactive.stdout)
        .unwrap()
        .trim()
        .to_owned();
    assert_ne!(interactive_url, expected_url);
    assert!(interactive_url.ends_with("/scratch/explore.html"));
    assert_eq!(
        fs::read_to_string(&opener_marker)
            .expect("interactive plain-terminal session should invoke OS browser opener")
            .trim(),
        interactive_url
    );
}

#[test]
fn page_show_records_only_review_pages_inside_the_calling_steps_checkout() {
    use rusqlite::params;

    let repo = TestRepo::new();
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let _server = MachineServer::start(env!("CARGO_BIN_EXE_lf"), home.path());
    let chat = seed_session(home.path(), repo.path(), "session_chat", true);
    let step = LfProcessId::new();
    let caller = agent_caller("session_review", step.clone());
    let db = rusqlite::Connection::open(home.path().join("loopflow.db")).unwrap();
    let graph = LfProcessId::new();
    // Keep the fixture open across the server's recovery passes.
    let pid = std::process::id();
    let os_started_at = loopflow_execution::process::os_process::process_started_at(pid).unwrap();
    let started_at = loopflow_storage::rows::now_unix();
    db.execute(
        "INSERT INTO run_attempts(lf_process_id,graph,compiled,started_at,cwd,pid,os_started_at)
         VALUES(?1,'proof','{}',?3,?2,?4,?5)",
        params![
            graph,
            repo.path().to_str().unwrap(),
            started_at,
            pid,
            os_started_at
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO run_steps(run_id,graph_lf_process_id,lf_process_id,node,iterations,started_at,pid,os_started_at)
         SELECT run_id,?1,?2,0,'[]',started_at,pid,os_started_at
         FROM run_attempts WHERE lf_process_id=?1",
        params![graph, step],
    )
    .unwrap();

    repo.create_file("review.html", "review");
    repo.create_file("other.html", "other");
    repo.create_file("notes.txt", "notes");
    let outside = home.path().join("outside.html");
    fs::write(&outside, "outside").unwrap();
    symlink(outside, repo.path().join("escape.html")).unwrap();
    let show = |page: &str, agent: Option<&str>| {
        let mut cmd = lf_cmd(repo.path(), home.path());
        if let Some(agent) = agent {
            cmd.env("LF_AGENT_CALLER", agent);
        }
        let output = cmd
            .args(["page", "show", page, "--print"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{page}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let recorded = || {
        db.query_row(
            "SELECT page_path FROM run_steps WHERE lf_process_id=?1",
            [&step],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    show("other.html", Some(&caller));
    assert_eq!(recorded(), "other.html");
    show("review.html", Some(&caller));
    show("other.html", None);
    show("other.html", Some(&chat));
    show("notes.txt", Some(&caller));
    show("escape.html", Some(&caller));
    db.execute(
        "UPDATE run_steps SET ended_at=started_at WHERE lf_process_id=?1",
        [&step],
    )
    .unwrap();
    show("other.html", Some(&caller));
    assert_eq!(recorded(), "review.html");
}
