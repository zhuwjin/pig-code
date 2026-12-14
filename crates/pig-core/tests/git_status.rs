use crate::common;

use common::{recv_until, setup};
use pig_protocol::{Event, Op};
use std::time::Duration;

fn git(dir: &std::path::Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn commit_all(dir: &std::path::Path, message: &str) {
    assert!(git(dir, &["add", "-A"]));
    assert!(git(
        dir,
        &[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-m",
            message
        ]
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_status_lists_unstaged_staged_and_untracked() {
    let (config_path, cwd, data_dir) = setup("git-status");
    if !git(&cwd, &["init"]) {
        eprintln!("git unavailable, skipping");
        return;
    }
    std::fs::write(cwd.join("a.txt"), "l1\nl2\nl3\n").unwrap();
    commit_all(&cwd, "init");

    // Unstaged modification: +2 -1; staged addition: +2; untracked: 4 lines
    std::fs::write(cwd.join("a.txt"), "l1\nL2\nL3\nl3\n").unwrap();
    std::fs::write(cwd.join("b.txt"), "x\ny\n").unwrap();
    assert!(git(&cwd, &["add", "b.txt"]));
    std::fs::write(cwd.join("c.txt"), "1\n2\n3\n4\n").unwrap();

    let agent = pig_core::spawn_agent_with_data_dir(Some(config_path), cwd.clone(), data_dir);
    agent
        .ops
        .send(Op::GitStatus { cwd: cwd.clone(), remote_device_id: None })
        .await
        .unwrap();
    let collected = recv_until(&agent.events, Duration::from_secs(5), |e| {
        matches!(e, Event::GitStatus { .. })
    })
    .await;
    let status = collected.iter().find_map(|e| match e {
        Event::GitStatus {
            is_git,
            branch,
            unstaged,
            staged,
            ..
        } => Some((*is_git, branch.clone(), unstaged.clone(), staged.clone())),
        _ => None,
    });
    let (is_git, branch, unstaged, staged) = status.expect("should receive GitStatus");
    assert!(is_git, "a git repo should have is_git=true");
    assert!(
        branch.as_deref().is_some_and(|b| !b.is_empty()),
        "a git repo should report its current branch"
    );

    let a = unstaged
        .iter()
        .find(|e| e.path == "a.txt")
        .expect("a.txt unstaged");
    assert_eq!((a.status.as_str(), a.additions, a.deletions), ("M", 2, 1));
    let c = unstaged
        .iter()
        .find(|e| e.path == "c.txt")
        .expect("c.txt untracked");
    assert_eq!((c.status.as_str(), c.additions, c.deletions), ("?", 4, 0));
    let b = staged
        .iter()
        .find(|e| e.path == "b.txt")
        .expect("b.txt staged");
    assert_eq!((b.status.as_str(), b.additions, b.deletions), ("A", 2, 0));

    // Raw unstaged diff
    agent
        .ops
        .send(Op::GitDiff {
            cwd: cwd.clone(),
            path: "a.txt".to_string(),
            staged: false,
            remote_device_id: None,
        })
        .await
        .unwrap();
    let collected = recv_until(&agent.events, Duration::from_secs(5), |e| {
        matches!(e, Event::GitDiff { .. })
    })
    .await;
    let diff = collected.iter().find_map(|e| match e {
        Event::GitDiff { diff, .. } => Some(diff.clone()),
        _ => None,
    });
    let diff = diff.expect("should receive GitDiff");
    assert!(
        diff.contains("-l2") && diff.contains("+L2"),
        "unstaged diff: {diff}"
    );

    // Untracked file diff: hand-assembled against /dev/null -> all additions
    agent
        .ops
        .send(Op::GitDiff {
            cwd: cwd.clone(),
            path: "c.txt".to_string(),
            staged: false,
            remote_device_id: None,
        })
        .await
        .unwrap();
    let collected = recv_until(
        &agent.events,
        Duration::from_secs(5),
        |e| matches!(e, Event::GitDiff { path, .. } if path == "c.txt"),
    )
    .await;
    let diff = collected.iter().find_map(|e| match e {
        Event::GitDiff { diff, .. } => Some(diff.clone()),
        _ => None,
    });
    let diff = diff.expect("should receive untracked GitDiff");
    assert!(
        diff.contains("+1") && diff.contains("+4") && !diff.contains("\n-"),
        "synthetic untracked diff should be all additions: {diff}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_status_non_repo_reports_not_git() {
    let (config_path, cwd, data_dir) = setup("git-status-nongit");
    if !git(&cwd, &["--version"]) {
        eprintln!("git unavailable, skipping");
        return;
    }
    let agent = pig_core::spawn_agent_with_data_dir(Some(config_path), cwd.clone(), data_dir);
    agent
        .ops
        .send(Op::GitStatus { cwd: cwd.clone(), remote_device_id: None })
        .await
        .unwrap();
    let collected = recv_until(&agent.events, Duration::from_secs(5), |e| {
        matches!(e, Event::GitStatus { .. })
    })
    .await;
    let status = collected.iter().find_map(|e| match e {
        Event::GitStatus { is_git, branch, .. } => Some((*is_git, branch.clone())),
        _ => None,
    });
    assert_eq!(
        status,
        Some((false, None)),
        "a non-git directory should have is_git=false and no branch"
    );
}
