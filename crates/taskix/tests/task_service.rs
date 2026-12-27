use std::time::Duration;

use agentix_memory::{IpcClient, ServiceConfig};
use serde_json::{Value, json};

#[tokio::test]
async fn serves_task_transactions_and_resumes_projections_with_memory_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let database = dir.path().join("tasks.db");
    let vault = dir.path().join("vault");
    std::fs::create_dir_all(vault.join("Work")).unwrap();
    std::fs::create_dir(vault.join(".obsidian")).unwrap();
    let output_lock = std::fs::File::create(vault.join("Work/.taskix.lock")).unwrap();
    output_lock.lock().unwrap();
    agentix_task::Store::open(&database).await.unwrap();
    std::fs::write(
        &config,
        format!("schema_version=1\n[storage]\npath={database:?}\n[documents]\nroot={vault:?}\ndirectory='Work'\n[memory]\nenabled=false\n"),
    )
    .unwrap();
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_taskix"));
    command
        .args(["--config", config.to_str().unwrap(), "serve"])
        .env_remove("TASKIX_MEMORY_ENABLED")
        .env("TASKIX_DECISION_ENABLED", "false")
        .env("TASKIX_LOGIN_SHELL", "/nonexistent")
        .kill_on_drop(true);
    let client = IpcClient::new(&config, ServiceConfig::default()).unwrap();
    let mut server = start(&mut command, &client).await;
    let project = register_project_over_rpc(&client, dir.path()).await;
    let request = |args: &[&str]| json!({"op":"command","args":args,"cwd":dir.path()});
    let project_id = project["result"]["id"].as_str().unwrap();
    let job = request(&[
        "--project",
        project_id,
        "--idempotency-key",
        "create-job",
        "job",
        "create",
        "--title",
        "Check durable result",
    ]);
    let mut cli = tokio::process::Command::new(env!("CARGO_BIN_EXE_taskix"));
    cli.args(["--config", config.to_str().unwrap(), "--json"])
        .args(
            job["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| arg.as_str().unwrap()),
        )
        .env("TASKIX_DECISION_ENABLED", "false")
        .current_dir(dir.path())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(2), cli.output())
        .await
        .expect("the shell CLI must return while a document projection is blocked")
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let first: Value = serde_json::from_slice(&output.stdout).unwrap();
    let replay = client.call(job).await.unwrap();
    assert_eq!(first["result"], replay["result"]);
    assert_eq!(first["sequence"], replay["sequence"]);
    let job_id = first["result"]["id"].as_str().unwrap();
    let listed = client
        .call(request(&["job", "show", job_id]))
        .await
        .unwrap();
    assert_eq!(listed["result"]["id"], job_id);
    let note = vault
        .join("Work")
        .join(first["result"]["document_path"].as_str().unwrap());
    assert!(
        !note.exists(),
        "the database result must not wait for document publication"
    );
    let status: Value = client.call(json!({"op":"status"})).await.unwrap();
    assert_eq!(status["tasks"]["online"], true);
    assert_eq!(status["memory"]["enabled"], false);
    let settings = client.call(json!({"op":"host_settings"})).await.unwrap();
    assert_eq!(settings["memory_enabled"], false);
    server.kill().await.unwrap();
    output_lock.unlock().unwrap();
    let mut server = start(&mut command, &client).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !note.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let reloaded = client.call(json!({"op":"reload"})).await.unwrap();
    assert_eq!(reloaded["reloaded"], true);
    let updated = std::fs::read_to_string(&config)
        .unwrap()
        .replace("enabled=false", "enabled=true");
    std::fs::write(&config, updated).unwrap();
    assert!(client.call(json!({"op":"reload"})).await.is_err());
    server.kill().await.unwrap();
}

#[tokio::test]
async fn task_add_rpc_creates_dependencies_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let database = dir.path().join("tasks.db");
    let vault = dir.path().join("vault");
    std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
    agentix_task::Store::open(&database).await.unwrap();
    std::fs::write(
        &config,
        format!("schema_version=1\n[storage]\npath={database:?}\n[documents]\nroot={vault:?}\ndirectory='Work'\n[memory]\nenabled=false\n"),
    )
    .unwrap();
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_taskix"));
    command
        .args(["--config", config.to_str().unwrap(), "serve"])
        .env_remove("TASKIX_MEMORY_ENABLED")
        .env("TASKIX_DECISION_ENABLED", "false")
        .kill_on_drop(true);
    let client = IpcClient::new(&config, ServiceConfig::default()).unwrap();
    let mut server = start(&mut command, &client).await;
    let call =
        async |method: &str, params: Value| {
            client.call(json!({
            "jsonrpc":"2.0", "id":1, "method":method, "params":params,
            "context":{"cwd":dir.path(),"session":"rpc-test","executor":"agent:codex:rpc-test"}
        })).await.unwrap()
        };
    let project = call("project.register", json!({"name":"Dependencies"})).await;
    let project = &project["result"]["result"]["id"];
    let job = call(
        "job.create",
        json!({"project":project,"title":"Check dependencies"}),
    )
    .await;
    let job = &job["result"]["result"]["id"];
    let first = call("task.add", json!({"job":job,"title":"First"})).await;
    assert_eq!(
        first["result"]["result"]["dependencies"],
        json!([]),
        "{first}"
    );
    let first = &first["result"]["result"]["id"];
    let second = call(
        "task.add",
        json!({"job":job,"title":"Second","dependencies":[]}),
    )
    .await;
    assert!(second["error"].is_null(), "{second}");
    let second = &second["result"]["result"]["id"];
    let first_id = first.as_str().unwrap();
    let prefix = &first_id[..first_id.len() - 1];
    let created = call("task.add", json!({
        "job":job,"name":"dependent-task","title":"Dependent","dependencies":[prefix,second,first]
    })).await;
    let expected = json!([first, second]);
    assert_eq!(
        created["result"]["result"]["dependencies"], expected,
        "{created}"
    );
    let id = &created["result"]["result"]["id"];
    let shown = call("task.show", json!({"id":id})).await;
    assert_eq!(
        shown["result"]["result"]["dependencies"], expected,
        "{shown}"
    );

    let before = call("job.show", json!({"id":job})).await;
    let rejected = call(
        "task.add",
        json!({
            "job":job,"title":"Rejected","dependencies":[first,"task_missing"]
        }),
    )
    .await;
    assert_eq!(rejected["error"]["code"], -32000, "{rejected}");
    assert!(
        rejected["error"]["message"]
            .as_str()
            .unwrap()
            .contains("task_missing")
    );
    let after = call("job.show", json!({"id":job})).await;
    assert_eq!(
        after["result"]["result"]["revision"],
        before["result"]["result"]["revision"]
    );
    let tasks = call("task.list", json!({"job":job})).await;
    assert_eq!(tasks["result"]["result"].as_array().unwrap().len(), 3);
    let ready = call("task.list", json!({"job":job,"ready":true})).await;
    assert_eq!(ready["result"]["result"].as_array().unwrap().len(), 2);

    let cli = client
        .call(json!({
            "op":"command","cwd":dir.path(),
            "args":["task","add","--job",job,"--title","CLI task",
                    "--dependency",first,"--dependency",second]
        }))
        .await
        .unwrap();
    assert_eq!(cli["result"]["dependencies"], expected, "{cli}");
    check_grouped_additions(&client, dir.path(), job).await;
    server.kill().await.unwrap();
}

async fn check_grouped_additions(client: &IpcClient, cwd: &std::path::Path, job: &Value) {
    let call = async |method: &str, params: Value| {
        client
            .call(json!({
                "jsonrpc":"2.0", "id":2, "method":method, "params":params,
                "context":{"cwd":cwd,"session":"rpc-test","executor":"agent:codex:rpc-test"}
            }))
            .await
            .unwrap()
    };
    let a = json!({"job":job,"title":"A","idempotency_key":"task-a"});
    let b = json!({"job":job,"title":"B","idempotency_key":"task-b"});
    let bad = json!({"job":job,"title":"conflict","idempotency_key":"task-a"});
    let params =
        json!({"items":[a,b,bad,{"job":job,"title":"Skipped","idempotency_key":"task-c"}]});
    let before = call("job.show", json!({"id":job})).await;
    let reply = call("task.add-many", params.clone()).await;
    let group = &reply["result"]["result"];
    assert_eq!(group["items"].as_array().map(Vec::len), Some(2), "{reply}");
    assert_eq!(group["error"]["code"], -32000);
    let items = &group["items"];
    assert_eq!(items[0]["result"]["last_session"], "rpc-test");
    assert_eq!(
        items[1]["result"]["position"].as_i64(),
        items[0]["result"]["position"].as_i64().map(|n| n + 1)
    );
    assert_eq!(call("task.add-many", params).await, reply);
    assert_eq!(call("task.add", b).await["result"], items[1]);
    let after = call("job.show", json!({"id":job})).await;
    assert_eq!(
        after["result"]["result"]["revision"].as_i64(),
        before["result"]["result"]["revision"]
            .as_i64()
            .map(|n| n + 2)
    );
    let invalid = call(
        "task.add-many",
        json!({"items":[a,{"job":job,"title":"X","session":"other"}]}),
    )
    .await;
    assert_eq!(invalid["error"]["code"], -32602);
}

async fn start(command: &mut tokio::process::Command, client: &IpcClient) -> tokio::process::Child {
    let mut server = command.spawn().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if client.call(json!({"op":"status"})).await.is_ok() {
                return;
            }
            assert!(
                server.try_wait().unwrap().is_none(),
                "Taskix must serve tasks when Memory and metrics are disabled"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    server
}

#[cfg(unix)]
struct DecisionFixture {
    directory: tempfile::TempDir,
    config: std::path::PathBuf,
    calls: std::path::PathBuf,
    client: IpcClient,
    server: tokio::process::Child,
    upstream: tokio::task::JoinHandle<()>,
}

#[cfg(unix)]
async fn start_decision_fixture() -> DecisionFixture {
    use std::os::unix::fs::PermissionsExt;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let database = dir.path().join("tasks.db");
    let vault = dir.path().join("vault");
    std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
    agentix_task::Store::open(&database).await.unwrap();
    let database = toml::Value::try_from(database).unwrap();
    let vault = toml::Value::try_from(vault).unwrap();
    std::fs::write(
        &config,
        format!("schema_version=1\n[storage]\npath={database}\n[documents]\nroot={vault}\ndirectory='Work'\n"),
    ).unwrap();
    let pass = dir.path().join("pass");
    std::fs::write(&pass, "#!/bin/sh\nprintf 'call\\n' >> \"$TASKIX_TEST_PASS_CALLS\"\n/bin/sleep 0.15\nprintf 'test-key\\n'\n").unwrap();
    std::fs::set_permissions(&pass, std::fs::Permissions::from_mode(0o700)).unwrap();
    let login_shell = dir.path().join("login-shell");
    std::fs::write(&login_shell, "#!/bin/sh\nexec /bin/sh -c \"$2\"\n").unwrap();
    std::fs::set_permissions(&login_shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    let calls = dir.path().join("calls");
    let provider = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_url = format!("http://{}/evaluate", provider.local_addr().unwrap());
    let login_shell = toml::Value::try_from(login_shell).unwrap();
    let previous = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("language='zh-CN'\n{previous}\n[memory]\nenabled=false\n[antigravity]\ndata_dir='~/antigravity-fixture'\n[shell]\nlogin={login_shell}\n[decisions]\nenabled=true\nurl={provider_url:?}\napi_key_pass='taskix/decisions'\nmin_confidence=0.8\nmetrics_enabled=true\n")).unwrap();
    let upstream = tokio::spawn(async move {
        for expected in [
            "test-key",
            "test-key",
            "test-key",
            "toml-decision-fixture",
            "toml-env-fixture",
            "test-key",
        ] {
            let (mut connection, _) = provider.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 1024];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = connection.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let head = String::from_utf8_lossy(&request).to_ascii_lowercase();
            assert!(head.contains(&format!("\r\nauthorization: bearer {expected}\r\n")));
            connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{\"ok\":true }").await.unwrap();
        }
    });
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_taskix"));
    command
        .args(["--config", config.to_str().unwrap(), "serve"])
        .env_clear()
        .env("HOME", dir.path())
        .env("PATH", dir.path())
        .env("http_proxy", "http://127.0.0.1:1")
        .env("NO_PROXY", "127.0.0.1")
        .env("TASKIX_TEST_PASS_CALLS", &calls)
        .env("TASKIX_TEST_KEY", "toml-env-fixture")
        .env("TASKIX_TEST_KEY_PASS", "unused/pass")
        .env("TASKIX_TEST_INDIRECT_PASS", "taskix/decisions")
        .kill_on_drop(true);
    let client = IpcClient::new(&config, ServiceConfig::default()).unwrap();
    let server = start(&mut command, &client).await;
    DecisionFixture {
        directory: dir,
        config,
        calls,
        client,
        server,
        upstream,
    }
}

async fn register_project_over_rpc(client: &IpcClient, cwd: &std::path::Path) -> Value {
    let setup = json!({"op":"command","args":["setup","obsidian","--no-reload"],"cwd":cwd});
    let error = client.call(setup).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("available only in the Taskix CLI")
    );
    let rpc = |method: &str, params: Value| {
        json!({
            "jsonrpc":"2.0", "id":"request-1", "method":method, "params":params,
            "context":{"cwd":cwd,"session":"rpc-test","executor":"agent:codex:rpc-test"}
        })
    };
    let checked = client.call(rpc("project.check", json!({}))).await.unwrap();
    assert_eq!(checked["id"], "request-1");
    assert_eq!(checked["result"]["result"]["tracking"]["enabled"], true);
    for version in [json!("1.0"), Value::Null] {
        let mut invalid = rpc("context", json!({}));
        invalid["jsonrpc"] = version;
        let reply = client.call(invalid).await.unwrap();
        assert_eq!(reply["id"], "request-1");
        assert_eq!(reply["error"]["code"], -32600);
    }
    for (method, params, code) in [
        ("context", json!(["wrong"]), -32602),
        ("init", json!({}), -32601),
        ("setup", json!({"target":"obsidian"}), -32601),
        (
            "issue.update",
            json!({"id":"test","clear_type":true,"issue_type":"bug"}),
            -32602,
        ),
        ("conversation.attach", json!({"job":"j","turns":[]}), -32602),
        (
            "job.create",
            json!({"title":"t","issue_revision":2}),
            -32602,
        ),
        (
            "task.done",
            json!({"id":"t","review_policy":"required"}),
            -32602,
        ),
        ("task.unknown", json!({}), -32601),
        ("task.list", json!({"ready":"true"}), -32602),
        ("context", json!({"session":"foreign"}), -32602),
        (
            "plan.create",
            json!({"task":"t","body":"hello","file":"other"}),
            -32602,
        ),
    ] {
        let invalid = client.call(rpc(method, params)).await.unwrap();
        assert_eq!(invalid["error"]["code"], code, "{invalid}");
    }
    let reply = client
        .call(rpc("project.register", json!({"name":"Test Project"})))
        .await
        .unwrap();
    reply["result"].clone()
}

#[cfg(unix)]
#[tokio::test]
async fn decision_requests_share_one_pass_lookup_and_reload_drops_the_key() {
    let DecisionFixture {
        directory: dir,
        config,
        calls,
        client,
        mut server,
        upstream,
    } = start_decision_fixture().await;
    let settings = client.call(json!({"op":"host_settings"})).await.unwrap();
    assert_eq!(settings["task_language"], "zh-CN");
    assert_eq!(settings["memory_enabled"], false);
    assert_eq!(
        settings["antigravity_data_dir"],
        dir.path().join("antigravity-fixture").to_str().unwrap()
    );
    assert_eq!(settings["decisions"]["model"], "jev-latest");
    assert_eq!(settings["decisions"]["min_confidence"], 0.8);
    assert_eq!(settings["decision_metrics_enabled"], true);
    assert!(!settings.to_string().contains("taskix/decisions"));
    assert!(
        !calls.exists(),
        "startup and status do not decrypt credentials"
    );
    let request = json!({"op":"decision","protocol":"typesafe","model":"jev-latest","body":{"model":"jev-latest"}});
    let (first, second) = tokio::join!(client.call(request.clone()), client.call(request.clone()));
    assert_eq!(first.unwrap()["ok"], true);
    assert_eq!(second.unwrap()["ok"], true);
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "call\n");
    assert_eq!(
        client.call(json!({"op":"reload"})).await.unwrap()["reloaded"],
        true
    );
    assert_eq!(client.call(request.clone()).await.unwrap()["ok"], true);
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "call\ncall\n");
    let direct = std::fs::read_to_string(&config).unwrap().replace(
        "api_key_pass='taskix/decisions'",
        "api_key='toml-decision-fixture'",
    );
    std::fs::write(&config, &direct).unwrap();
    assert_eq!(
        client.call(json!({"op":"reload"})).await.unwrap()["reloaded"],
        true
    );
    assert_eq!(client.call(request.clone()).await.unwrap()["ok"], true);
    assert_eq!(std::fs::read_to_string(&calls).unwrap(), "call\ncall\n");
    for op in ["status", "host_settings"] {
        let response = client.call(json!({"op":op})).await.unwrap();
        assert!(!response.to_string().contains("toml-decision-fixture"));
    }
    for (name, source) in [
        ("TASKIX_TEST_KEY", "environment"),
        ("TASKIX_TEST_INDIRECT", "pass"),
    ] {
        let contents = direct.replace(
            "api_key='toml-decision-fixture'",
            &format!("api_key_env='{name}'"),
        );
        std::fs::write(&config, &contents).unwrap();
        assert_eq!(
            client.call(json!({"op":"reload"})).await.unwrap()["reloaded"],
            true
        );
        let status = client.call(json!({"op":"status"})).await.unwrap();
        assert_eq!(status["decisions"]["credential_source"], source);
        assert_eq!(client.call(request.clone()).await.unwrap()["ok"], true);
        assert!(!status.to_string().contains(name));
    }
    assert_eq!(
        std::fs::read_to_string(&calls).unwrap(),
        "call\ncall\ncall\n"
    );
    std::fs::write(
        &config,
        direct.replace(
            "api_key='toml-decision-fixture'",
            "api_key='toml-decision-fixture'\napi_key_env='TASKIX_TEST_KEY'",
        ),
    )
    .unwrap();
    assert!(client.call(json!({"op":"reload"})).await.is_err());
    assert_eq!(
        client.call(json!({"op":"status"})).await.unwrap()["decisions"]["credential_source"],
        "pass"
    );
    upstream.await.unwrap();
    server.kill().await.unwrap();
}

#[tokio::test]
async fn decision_requests_use_the_environment_proxy_for_each_destination_scheme() {
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    for (scheme, variable, expected) in [
        (
            "http",
            "HTTP_PROXY",
            "POST http://decision.invalid/evaluate HTTP/1.1\r\n",
        ),
        (
            "https",
            "https_proxy",
            "CONNECT decision.invalid:443 HTTP/1.1\r\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.toml");
        let database = dir.path().join("tasks.db");
        let vault = dir.path().join("vault");
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        agentix_task::Store::open(&database).await.unwrap();
        let database = toml::Value::try_from(database).unwrap();
        let vault = toml::Value::try_from(vault).unwrap();
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let ipc = IpcClient::new(&config, ServiceConfig::default()).unwrap();

        std::fs::write(
            &config,
            format!(
                "schema_version=1\n[storage]\npath={database}\n[documents]\nroot={vault}\ndirectory='Work'\n"
            ),
        )
        .unwrap();
        // Set decision defaults in the child environment so Windows bootstrap does not spawn a grandchild.
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_taskix"));
        command
            .args(["--config", config.to_str().unwrap(), "serve"])
            .env_clear()
            .env("TASKIX_LOGIN_SHELL", "/nonexistent")
            .env("TASKIX_DECISION_ENABLED", "true")
            .env("TASKIX_DECISION_API_KEY", "proxy-test")
            .env(
                "TASKIX_DECISION_URL",
                format!("{scheme}://decision.invalid/evaluate"),
            )
            .env(variable, format!("http://{proxy_addr}"))
            .kill_on_drop(true);
        // Winsock needs SystemRoot even in an otherwise isolated test process.
        #[cfg(windows)]
        command.env("SystemRoot", std::env::var_os("SystemRoot").unwrap());
        let mut server = start(&mut command, &ipc).await;
        let request = ipc.call(json!({
            "op":"decision","protocol":"typesafe","model":"jev-latest","body":{"model":"jev-latest"}
        }));
        let respond = async {
            let (connection, _) = tokio::time::timeout(Duration::from_secs(3), proxy.accept())
                .await
                .expect("the request must reach the configured proxy")
                .unwrap();
            let mut connection = BufReader::new(connection);
            let mut line = String::new();
            connection.read_line(&mut line).await.unwrap();
            assert_eq!(line, expected);
            let response: &[u8] = if scheme == "http" {
                b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}"
            } else {
                // Reaching CONNECT verifies HTTPS proxy selection without an external TLS server.
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            };
            connection.get_mut().write_all(response).await.unwrap();
        };
        let (result, ()) = tokio::join!(request, respond);
        if scheme == "http" {
            assert_eq!(result.unwrap()["ok"], true);
        } else {
            assert!(result.is_err());
        }
        server.kill().await.unwrap();
        assert!(
            ipc.call(json!({"op":"status"})).await.is_err(),
            "stopping the spawned process must stop the Taskix service"
        );
    }
}
