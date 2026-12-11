//! Offline end-to-end tests of separate agent CLI invocations, with no configured API keys.
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Output};
use tsundoku_core::agent_translation::{AgentChapter, TranslationJob};
use tsundoku_core::config::PromptsConfig;
use tsundoku_core::work_queue::WorkQueue;

fn invoke(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tsundoku"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .args(args)
        .output()
        .unwrap()
}
fn successful(root: &Path, args: &[&str]) -> Value {
    let output = invoke(root, args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn fixture(root: &Path, sealed: bool) {
    let chapters = vec![
        AgentChapter {
            number: 1,
            title: "첫 장".into(),
            url: "https://novelpia.com/viewer/1".into(),
        },
        AgentChapter {
            number: 2,
            title: "둘째 장".into(),
            url: "https://novelpia.com/viewer/2".into(),
        },
    ];
    let job = TranslationJob::new(
        "https://novelpia.com/novel/3291".into(),
        "소설".into(),
        "novelpia".into(),
        "Korean".into(),
        3,
        &PromptsConfig::default(),
        chapters,
    );
    let mut q = WorkQueue::create(
        &root.join("work.sqlite3"),
        &serde_json::to_value(&job).unwrap(),
    )
    .unwrap();
    q.add_tasks(&[job.novel_title_task()]).unwrap();
    for chapter in &job.chapters {
        q.add_tasks(&job.chapter_tasks(chapter, "가나다라마바").unwrap())
            .unwrap();
    }
    if sealed {
        q.seal().unwrap();
    }
}

#[test]
fn separate_invocations_track_assignments_reject_stale_results_and_export() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fixture(root, true);
    let project = root.to_str().unwrap();
    let first = successful(
        root,
        &["agent", "claim", "--project", project, "--worker", "alice"],
    );
    let task = first["assignment"]["task"]["id"].as_str().unwrap();
    let token = first["assignment"]["token"].as_str().unwrap();
    assert_eq!(task, "novel-title");
    let status = successful(root, &["agent", "status", "--project", project]);
    assert_eq!(status["status"]["assigned"], 1);
    assert_eq!(status["assignments"][0]["token"], token);
    let blocked = successful(
        root,
        &["agent", "claim", "--project", project, "--worker", "bob"],
    );
    assert!(blocked["assignment"].is_null());
    assert_eq!(blocked["status"]["completed"], 0);
    successful(
        root,
        &[
            "agent",
            "release",
            "--project",
            project,
            "--task",
            task,
            "--token",
            token,
        ],
    );
    let renewed = successful(
        root,
        &["agent", "claim", "--project", project, "--worker", "bob"],
    );
    let renewed_token = renewed["assignment"]["token"].as_str().unwrap();
    assert_ne!(token, renewed_token);
    let file = root.join("answer.txt");
    std::fs::write(&file, "Novel\n").unwrap();
    let filename = file.to_str().unwrap();
    assert!(
        !invoke(
            root,
            &[
                "agent",
                "submit",
                "--project",
                project,
                "--task",
                task,
                "--token",
                token,
                "--file",
                filename
            ]
        )
        .status
        .success()
    );
    for _ in 0..2 {
        successful(
            root,
            &[
                "agent",
                "submit",
                "--project",
                project,
                "--task",
                task,
                "--token",
                renewed_token,
                "--file",
                filename,
            ],
        );
    }
    let mut seen = vec![task.to_string()];
    loop {
        let claim = successful(
            root,
            &["agent", "claim", "--project", project, "--worker", "alice"],
        );
        if claim["assignment"].is_null() {
            break;
        }
        let assignment = &claim["assignment"];
        let id = assignment["task"]["id"].as_str().unwrap();
        let token = assignment["token"].as_str().unwrap();
        let text = if assignment["task"]["kind"] == "translation.title" {
            "Chapter"
        } else {
            "Translated paragraph"
        };
        std::fs::write(&file, text).unwrap();
        successful(
            root,
            &[
                "agent",
                "submit",
                "--project",
                project,
                "--task",
                id,
                "--token",
                token,
                "--file",
                filename,
            ],
        );
        seen.push(id.into());
    }
    assert_eq!(seen.len(), 7);
    let status = successful(root, &["agent", "status", "--project", project]);
    assert_eq!(status["status"]["completed"], 7);
    assert_eq!(status["status"]["assigned"], 0);
    let export = successful(root, &["agent", "export", "--project", project]);
    assert_eq!(export["files"].as_array().unwrap().len(), 3);
    assert_eq!(
        std::fs::read_to_string(root.join("translations/chapter-1.txt")).unwrap(),
        "Chapter\n\nTranslated paragraph\n\nTranslated paragraph\n"
    );
    successful(root, &["agent", "export", "--project", project]);
    let inspected = successful(
        root,
        &[
            "agent",
            "inspect",
            "--project",
            project,
            "--task",
            "novel-title",
        ],
    );
    assert_eq!(inspected["task"]["result"], json!("Novel"));
}

#[test]
fn resume_seals_staged_work_without_network_or_api_configuration() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    fixture(&project, false);
    let root = temp.path();
    let path = project.to_str().unwrap();
    assert!(
        !invoke(
            root,
            &["agent", "claim", "--project", path, "--worker", "agent"]
        )
        .status
        .success()
    );
    let prepared = successful(
        root,
        &[
            "agent",
            "prepare",
            "https://novelpia.com/novel/3291",
            "--project",
            path,
        ],
    );
    assert_eq!(prepared["status"]["sealed"], true);
    assert_eq!(prepared["status"]["total"], 7);
    successful(
        root,
        &[
            "agent",
            "prepare",
            "https://novelpia.com/novel/3291",
            "--project",
            path,
        ],
    );
    assert!(
        !invoke(
            root,
            &[
                "agent",
                "prepare",
                "https://novelpia.com/novel/3291",
                "--project",
                path,
                "--chunk-size",
                "5"
            ]
        )
        .status
        .success()
    );
    assert!(
        !invoke(
            root,
            &[
                "agent",
                "prepare",
                "https://novelpia.com/novel/3292",
                "--project",
                path
            ]
        )
        .status
        .success()
    );
}
