use crate::common;

use common::{new_session, recv_until, setup};
use pig_protocol::{Event, Op};
use std::time::Duration;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspaces_add_list_remove() {
    let (config_path, cwd, data_dir) = setup("m7-workspaces");
    let agent =
        pig_core::spawn_agent_with_data_dir(Some(config_path), cwd.clone(), data_dir.clone());
    let events = agent.events.clone();
    let _sid = new_session(&agent, cwd.clone()).await;

    // Initially empty
    agent.ops.send(Op::ListWorkspaces).await.unwrap();
    let collected = recv_until(&events, Duration::from_secs(5), |e| {
        matches!(e, Event::WorkspaceList { .. })
    })
    .await;
    let Some(Event::WorkspaceList { workspaces }) = collected.last() else {
        panic!()
    };
    assert!(
        workspaces.is_empty(),
        "initial workspace list should be empty"
    );

    let p1 = cwd.join("proj-a");
    let p2 = cwd.join("proj-b");
    std::fs::create_dir_all(&p1).unwrap();
    std::fs::create_dir_all(&p2).unwrap();

    agent
        .ops
        .send(Op::AddWorkspace {
            path: p1.clone(),
            remote_device_id: None,
        })
        .await
        .unwrap();
    agent
        .ops
        .send(Op::AddWorkspace {
            path: p2.clone(),
            remote_device_id: None,
        })
        .await
        .unwrap();
    // Duplicate add is idempotent
    agent
        .ops
        .send(Op::AddWorkspace {
            path: p1.clone(),
            remote_device_id: None,
        })
        .await
        .unwrap();

    let mut last = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(1), events.recv()).await
        else {
            continue;
        };
        if let Event::WorkspaceList { workspaces } = event {
            last = Some(workspaces);
        }
        if last.as_ref().is_some_and(|p| p.len() == 2) {
            break;
        }
    }
    let workspaces = last.expect("should receive WorkspaceList");
    assert_eq!(
        workspaces.len(),
        2,
        "duplicate add should be idempotent: {workspaces:?}"
    );
    assert!(workspaces.iter().any(|p| p.path == p1 && p.added_at > 0));

    // Remove an existing path + a nonexistent one (must not blow up): remove = mark hidden, entry kept
    agent
        .ops
        .send(Op::RemoveWorkspace {
            path: p1.clone(),
            remote_device_id: None,
        })
        .await
        .unwrap();
    agent
        .ops
        .send(Op::RemoveWorkspace {
            path: cwd.join("nonexistent"),
            remote_device_id: None,
        })
        .await
        .unwrap();

    let mut last = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let Ok(Ok(event)) = tokio::time::timeout(Duration::from_secs(1), events.recv()).await
        else {
            continue;
        };
        if let Event::WorkspaceList { workspaces } = event {
            last = Some(workspaces);
        }
        if last
            .as_ref()
            .is_some_and(|ps| ps.iter().any(|p| p.path == p1 && p.hidden))
        {
            break;
        }
    }
    let workspaces = last.unwrap();
    let visible: Vec<_> = workspaces.iter().filter(|p| !p.hidden).collect();
    assert_eq!(
        visible.len(),
        1,
        "only p2 should remain visible after remove: {workspaces:?}"
    );
    assert_eq!(visible[0].path, p2);
    assert!(
        workspaces.iter().any(|p| p.path == p1 && p.hidden),
        "p1 should be a hidden entry"
    );

    // Persistence check: reopen the store, hidden entries are kept (including proj-a)
    let store = pig_core::store::Store::open(&data_dir).unwrap();
    let persisted = store.workspaces();
    assert!(
        persisted.iter().any(|p| p.path == p1 && p.hidden)
            && persisted.iter().any(|p| p.path == p2 && !p.hidden),
        "{persisted:?}"
    );

    // Create a session under a hidden workspace -> visibility auto-restored
    agent
        .ops
        .send(Op::RemoveWorkspace {
            path: cwd.clone(),
            remote_device_id: None,
        })
        .await
        .unwrap();
    let _sid2 = new_session(&agent, cwd.clone()).await;
    let collected = recv_until(&events, Duration::from_secs(5), |e| {
        matches!(
            e,
            Event::WorkspaceList { workspaces }
            if workspaces.iter().any(|p| p.path == cwd && !p.hidden)
        )
    })
    .await;
    assert!(
        collected.last().is_some(),
        "creating a session in a hidden workspace should restore visibility"
    );

    // Remote workspaces can share the same path spelling as a local workspace without colliding,
    // and sessions bound to a remote_device_id resolve through the registered EnvironmentResolver.
    let resolved_ids = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    struct StubResolver(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl pig_core::task::EnvironmentResolver for StubResolver {
        fn resolve(
            &self,
            remote_device_id: &str,
        ) -> Result<pig_core::task::ExecutionEnvironment, String> {
            self.0.lock().unwrap().push(remote_device_id.to_string());
            Ok(pig_core::task::ExecutionEnvironment::local())
        }
    }
    agent
        .set_environment_resolver(std::sync::Arc::new(StubResolver(resolved_ids.clone())))
        .expect("register environment resolver");

    let remote_path = std::path::PathBuf::from("/home/jin/remote-app");
    agent
        .ops
        .send(Op::AddWorkspace {
            path: remote_path.clone(),
            remote_device_id: Some("rdev-ssh-1".to_string()),
        })
        .await
        .unwrap();
    let collected = recv_until(&events, Duration::from_secs(5), |e| {
        matches!(
            e,
            Event::WorkspaceList { workspaces }
            if workspaces.iter().any(|w| w.path == remote_path && w.remote_device_id.as_deref() == Some("rdev-ssh-1"))
        )
    })
    .await;
    assert!(collected.last().is_some(), "remote workspace should appear in WorkspaceList");

    agent
        .ops
        .send(Op::NewSession {
            cwd: remote_path.clone(),
            provider_id: None,
            model_id: None,
            reasoning_level: None,
            permissions: None,
            plan_enabled: None,
            bot_id: None,
            global: false,
            remote_device_id: Some("rdev-ssh-1".to_string()),
            worktree: false,
            channel_id: None,
        })
        .await
        .unwrap();
    let configured = recv_until(&events, Duration::from_secs(5), |e| {
        matches!(
            e,
            Event::SessionConfigured { cwd, remote_device_id, .. }
            if *cwd == remote_path && remote_device_id.as_deref() == Some("rdev-ssh-1")
        )
    })
    .await;
    assert!(
        configured.last().is_some(),
        "remote session should emit SessionConfigured with preserved POSIX path and remote_device_id"
    );
    assert_eq!(
        resolved_ids.lock().unwrap().as_slice(),
        &["rdev-ssh-1".to_string()]
    );

    agent.shutdown();
}
