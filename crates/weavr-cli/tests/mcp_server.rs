//! End-to-end stdio integration tests for the feature-gated `weavr mcp` server.

#[cfg(not(feature = "mcp"))]
#[test]
fn mcp_subcommand_unavailable_without_feature() {
    assert_cmd::Command::cargo_bin("weavr")
        .unwrap()
        .arg("mcp")
        .assert()
        .failure();
}

#[cfg(feature = "mcp")]
mod mcp_enabled {
    use std::io::{BufRead, BufReader, Write};
    use std::path::Path;
    use std::process::{Child, ChildStdin, ChildStdout, Command as StdCommand, Stdio};

    use serde_json::{json, Value};

    struct McpClient {
        child: Child,
        stdin: Option<ChildStdin>,
        stdout: BufReader<ChildStdout>,
        next_id: u64,
    }

    impl McpClient {
        fn spawn(cwd: &Path) -> Self {
            let bin = env!("CARGO_BIN_EXE_weavr");
            let mut child = StdCommand::new(bin)
                .arg("mcp")
                .current_dir(cwd)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("failed to spawn `weavr mcp`");

            let stdin = child.stdin.take().expect("piped stdin");
            let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));

            Self {
                child,
                stdin: Some(stdin),
                stdout,
                next_id: 1,
            }
        }

        fn send_raw_line(&mut self, line: &str) {
            let stdin = self.stdin.as_mut().expect("stdin still open");
            writeln!(stdin, "{line}").expect("write line to stdin");
            stdin.flush().expect("flush stdin");
        }

        fn read_response(&mut self) -> Value {
            let mut line = String::new();
            let n = self
                .stdout
                .read_line(&mut line)
                .expect("read line from stdout");
            assert!(n > 0, "unexpected EOF from `weavr mcp` stdout");
            serde_json::from_str(line.trim()).unwrap_or_else(|e| {
                panic!("expected valid single-line JSON-RPC response, got `{line}`: {e}")
            })
        }

        fn request(&mut self, method: &str, params: &Value) -> Value {
            let id = self.next_id;
            self.next_id += 1;
            let payload = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            });
            self.send_raw_line(&payload.to_string());
            let resp = self.read_response();
            assert_eq!(resp["jsonrpc"], "2.0");
            assert_eq!(resp["id"], id);
            resp
        }

        fn notify(&mut self, method: &str, params: &Value) {
            let payload = json!({
                "jsonrpc": "2.0",
                "method": method,
                "params": params,
            });
            self.send_raw_line(&payload.to_string());
        }

        fn handshake(&mut self) -> Value {
            let init = self.request(
                "initialize",
                &json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "weavr-test", "version": "0.1.0" }
                }),
            );
            self.notify("notifications/initialized", &json!({}));
            init
        }

        fn call_tool(&mut self, name: &str, arguments: &Value) -> Value {
            let resp = self.request(
                "tools/call",
                &json!({
                    "name": name,
                    "arguments": arguments,
                }),
            );
            assert!(
                resp.get("error").is_none(),
                "unexpected JSON-RPC error for {name}: {resp}"
            );
            resp["result"].clone()
        }

        fn call_tool_json(&mut self, name: &str, arguments: &Value) -> Value {
            let result = self.call_tool(name, arguments);
            assert_ne!(
                result.get("isError").and_then(Value::as_bool),
                Some(true),
                "tool `{name}` returned error: {result}"
            );
            let text = result["content"][0]["text"]
                .as_str()
                .expect("tool content text");
            serde_json::from_str(text).expect("tool text should be valid JSON")
        }

        fn finish(mut self) {
            // Close stdin to signal clean EOF shutdown
            drop(self.stdin.take());
            let status = self.child.wait().expect("wait for `weavr mcp`");
            assert!(status.success(), "`weavr mcp` exited with {status}");
        }
    }

    fn init_git_repo_with_conflicts() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run_git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .args(args)
                .current_dir(dir.path())
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };

        run_git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "use std::collections::HashMap;\n\nfn shared_one() -> i32 { 1 }\nfn shared_two() -> i32 { 2 }\nfn shared_three() -> i32 { 3 }\n\nfn greet() -> &'static str {\n    \"base\"\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/config.ts"),
            "export function getLabel(): string {\n  return \"base\";\n}\n",
        )
        .unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-q", "-m", "base"]);

        run_git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "use std::collections::HashMap;\nuse std::path::PathBuf;\n\nfn shared_one() -> i32 { 1 }\nfn shared_two() -> i32 { 2 }\nfn shared_three() -> i32 { 3 }\n\nfn greet() -> &'static str {\n    \"feature\"\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/config.ts"),
            "export function getLabel(): string {\n  return \"feature\";\n}\n",
        )
        .unwrap();
        run_git(&["commit", "-q", "-am", "feature"]);

        run_git(&["checkout", "-q", "main"]);
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "use std::collections::HashMap;\nuse std::io;\n\nfn shared_one() -> i32 { 1 }\nfn shared_two() -> i32 { 2 }\nfn shared_three() -> i32 { 3 }\n\nfn greet() -> &'static str {\n    \"main\"\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("src/config.ts"),
            "export function getLabel(): string {\n  return \"main\";\n}\n",
        )
        .unwrap();
        run_git(&["commit", "-q", "-am", "main"]);

        let merge = StdCommand::new("git")
            .args(["merge", "feature"])
            .current_dir(dir.path())
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(!merge.status.success(), "expected merge conflict");

        dir
    }

    #[test]
    fn stdio_handshake_and_tools_list_annotations() {
        let dir = tempfile::tempdir().unwrap();
        let mut client = McpClient::spawn(dir.path());

        let init = client.handshake();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "weavr");
        assert_eq!(
            init["result"]["capabilities"]["tools"]["listChanged"],
            false
        );

        let list = client.request("tools/list", &json!({}));
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 5);

        let find_tool = |name: &str| {
            tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("tool {name} missing"))
        };

        let list_t = find_tool("list_conflicts");
        assert_eq!(list_t["annotations"]["readOnlyHint"], true);
        assert_eq!(list_t["annotations"]["destructiveHint"], false);
        assert_eq!(list_t["annotations"]["idempotentHint"], true);

        let inspect_t = find_tool("inspect_conflicts");
        assert_eq!(inspect_t["annotations"]["readOnlyHint"], true);
        assert_eq!(inspect_t["annotations"]["destructiveHint"], false);
        assert_eq!(inspect_t["annotations"]["idempotentHint"], true);

        let ast_t = find_tool("ast_merge_conflicts");
        assert_eq!(ast_t["annotations"]["readOnlyHint"], false);
        assert_eq!(ast_t["annotations"]["destructiveHint"], false);
        assert_eq!(ast_t["annotations"]["idempotentHint"], true);

        let apply_t = find_tool("apply_resolutions");
        assert_eq!(apply_t["annotations"]["readOnlyHint"], false);
        assert_eq!(apply_t["annotations"]["destructiveHint"], true);
        assert_eq!(apply_t["annotations"]["idempotentHint"], false);

        let check_t = find_tool("check_conflicts");
        assert_eq!(check_t["annotations"]["readOnlyHint"], true);
        assert_eq!(check_t["annotations"]["destructiveHint"], false);
        assert_eq!(check_t["annotations"]["idempotentHint"], true);

        client.finish();
    }

    fn norm_path(path: &str) -> String {
        path.replace('\\', "/")
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn end_to_end_git_workflow_over_stdio() {
        let repo = init_git_repo_with_conflicts();
        let mut client = McpClient::spawn(repo.path());
        client.handshake();

        // 1. list_conflicts discovers both conflicted files
        let listed = client.call_tool_json("list_conflicts", &json!({ "vcs": "git" }));
        let mut conflicted: Vec<String> = listed["conflicted_files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| norm_path(v.as_str().unwrap()))
            .collect();
        conflicted.sort_unstable();
        assert_eq!(conflicted, vec!["src/config.ts", "src/lib.rs"]);

        // 2. inspect_conflicts with context_lines + include_ast_preview
        let inspected = client.call_tool_json(
            "inspect_conflicts",
            &json!({
                "vcs": "git",
                "context_lines": 5,
                "include_ast_preview": true
            }),
        );
        let files = inspected["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        let rs_file = files
            .iter()
            .find(|f| norm_path(f["file"].as_str().unwrap()) == "src/lib.rs")
            .unwrap();
        assert_eq!(rs_file["language"], "rust");
        assert_eq!(rs_file["format"], "git");
        assert_eq!(rs_file["hunks"].as_array().unwrap().len(), 2);
        assert_eq!(
            rs_file["hunks"][0]["content_hash"].as_str().unwrap().len(),
            16
        );

        // 3. ast_merge_conflicts dry_run does not modify disk
        let rs_before = std::fs::read_to_string(repo.path().join("src/lib.rs")).unwrap();
        let dry_ast = client.call_tool_json(
            "ast_merge_conflicts",
            &json!({
                "files": ["src/lib.rs"],
                "dry_run": true,
                "partial": true
            }),
        );
        assert_eq!(dry_ast["results"][0]["written"], false);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("src/lib.rs")).unwrap(),
            rs_before
        );

        // 4. ast_merge_conflicts partial resolves AST-mergeable hunks and preserves semantic ones
        let ast_run = client.call_tool_json(
            "ast_merge_conflicts",
            &json!({
                "vcs": "git",
                "partial": true
            }),
        );
        #[cfg(feature = "ast-rust")]
        {
            let rs_ast = ast_run["results"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| norm_path(r["path"].as_str().unwrap()) == "src/lib.rs")
                .unwrap();
            assert_eq!(rs_ast["hunks_resolved"], 1);
            assert_eq!(rs_ast["unresolved_hunks"], json!([1]));
            assert_eq!(rs_ast["written"], true);
        }
        #[cfg(not(feature = "ast-rust"))]
        let _ = ast_run;

        // 5. Re-inspect remaining hunks and resolve via typed JSON (including quotes/backticks/newlines)
        let remaining = client.call_tool_json("inspect_conflicts", &json!({ "vcs": "git" }));
        let mut manifest_files = Vec::new();
        for file in remaining["files"].as_array().unwrap() {
            let path = file["file"].as_str().unwrap();
            let hunks = file["hunks"].as_array().unwrap();
            let mut resolutions = Vec::new();
            for hunk in hunks {
                let id = hunk["id"].as_u64().unwrap();
                let hash = hunk["content_hash"].as_str().unwrap();
                if norm_path(path) == "src/config.ts" {
                    // Multiline manual code with single quotes, double quotes, backticks, escapes
                    let content =
                        "  const combined = `main + \"feature\" ('\\n')`;\n  return combined;";
                    resolutions.push(json!({
                        "hunk_id": id,
                        "expected_hash": hash,
                        "strategy": "manual",
                        "content": content,
                        "confidence": 94,
                        "rationale": "Combined both branch labels with template literal"
                    }));
                } else {
                    resolutions.push(json!({
                        "hunk_id": id,
                        "expected_hash": hash,
                        "strategy": "left",
                        "confidence": 90,
                        "rationale": "Keep main greeting"
                    }));
                }
            }
            manifest_files.push(json!({
                "path": path,
                "resolutions": resolutions
            }));
        }

        let applied = client.call_tool_json(
            "apply_resolutions",
            &json!({
                "files": manifest_files,
                "fail_on_ambiguous": true
            }),
        );
        for res in applied["results"].as_array().unwrap() {
            assert_eq!(
                res["written"], true,
                "expected written=true for {res}; ast_run={ast_run}; remaining={remaining}"
            );
            assert_eq!(res["unresolved_hunks"], json!([]));
        }

        // Verify multiline manual code with special chars landed verbatim
        let ts_content = std::fs::read_to_string(repo.path().join("src/config.ts")).unwrap();
        assert!(ts_content.contains("  const combined = `main + \"feature\" ('\\n')`;"));
        assert!(ts_content.contains("  return combined;"));

        // 6. check_conflicts confirms zero conflict markers remain
        let checked = client.call_tool_json(
            "check_conflicts",
            &json!({
                "files": ["src/lib.rs", "src/config.ts"]
            }),
        );
        assert_eq!(checked["total_conflicts"], 0);

        client.finish();
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn apply_resolutions_proposals_path_and_hash_guard_over_stdio() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("a.rs");
        let file_b = dir.path().join("b.rs");
        let conflict =
            "before\n<<<<<<< HEAD\nfn f() { 1 }\n=======\nfn f() { 2 }\n>>>>>>> branch\nafter\n";
        std::fs::write(&file_a, conflict).unwrap();
        std::fs::write(&file_b, conflict).unwrap();

        let mut client = McpClient::spawn(dir.path());
        client.handshake();

        let inspected = client.call_tool_json(
            "inspect_conflicts",
            &json!({ "files": [file_a.to_str().unwrap(), file_b.to_str().unwrap()] }),
        );
        let hash_a = inspected["files"][0]["hunks"][0]["content_hash"]
            .as_str()
            .unwrap()
            .to_string();

        // 1. Stale hash on file_b rejects atomically with isError: true and touches neither file
        let mismatch = client.call_tool(
            "apply_resolutions",
            &json!({
                "files": [
                    {
                        "path": file_a.to_str().unwrap(),
                        "resolutions": [{ "hunk_id": 0, "expected_hash": hash_a, "strategy": "left" }]
                    },
                    {
                        "path": file_b.to_str().unwrap(),
                        "resolutions": [{ "hunk_id": 0, "expected_hash": "deadbeefdeadbeef", "strategy": "right" }]
                    }
                ]
            }),
        );
        assert_eq!(mismatch["isError"], true);
        assert!(mismatch["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Hash mismatch"));
        assert_eq!(std::fs::read_to_string(&file_a).unwrap(), conflict);
        assert_eq!(std::fs::read_to_string(&file_b).unwrap(), conflict);

        // 2. proposals_path with dry_run validates without writing proposals file
        let proposals_path = dir.path().join("proposals.json");
        let dry_proposals = client.call_tool_json(
            "apply_resolutions",
            &json!({
                "files": [
                    {
                        "path": file_a.to_str().unwrap(),
                        "resolutions": [{
                            "hunk_id": 0,
                            "expected_hash": hash_a,
                            "strategy": "manual",
                            "content": "fn f() { 3 }",
                            "confidence": 88,
                            "rationale": "Summed branches"
                        }]
                    }
                ],
                "proposals_path": proposals_path.to_str().unwrap(),
                "dry_run": true
            }),
        );
        assert_eq!(dry_proposals["proposals_written"], false);
        assert!(!proposals_path.exists());

        // 3. proposals_path without dry_run writes version 1 manifest and leaves source untouched
        let written_proposals = client.call_tool_json(
            "apply_resolutions",
            &json!({
                "files": [
                    {
                        "path": file_a.to_str().unwrap(),
                        "resolutions": [{
                            "hunk_id": 0,
                            "expected_hash": hash_a,
                            "strategy": "manual",
                            "content": "fn f() { 3 }",
                            "confidence": 88,
                            "rationale": "Summed branches"
                        }]
                    }
                ],
                "proposals_path": proposals_path.to_str().unwrap()
            }),
        );
        assert_eq!(written_proposals["proposals_written"], true);
        assert_eq!(written_proposals["results"][0]["written"], false);
        assert!(written_proposals["review_command"]
            .as_str()
            .unwrap()
            .starts_with("weavr --proposals "));
        assert!(proposals_path.exists());
        assert_eq!(std::fs::read_to_string(&file_a).unwrap(), conflict);

        // Verify the written manifest is accepted cleanly by `weavr resolve --dry-run`
        let cli_check = StdCommand::new(env!("CARGO_BIN_EXE_weavr"))
            .args([
                "resolve",
                "--dry-run",
                "--format=json",
                "--resolutions",
                proposals_path.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(cli_check.status.success());

        // 4. proposals_path + auto_stage returns tool error
        let invalid_combo = client.call_tool(
            "apply_resolutions",
            &json!({
                "files": [
                    {
                        "path": file_a.to_str().unwrap(),
                        "resolutions": [{ "hunk_id": 0, "strategy": "left" }]
                    }
                ],
                "proposals_path": proposals_path.to_str().unwrap(),
                "auto_stage": true
            }),
        );
        assert_eq!(invalid_combo["isError"], true);

        client.finish();
    }

    #[test]
    fn protocol_and_tool_validation_errors_over_stdio() {
        let dir = tempfile::tempdir().unwrap();
        let txt_file = dir.path().join("notes.txt");
        let conflict = "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> branch\n";
        std::fs::write(&txt_file, conflict).unwrap();

        let mut client = McpClient::spawn(dir.path());
        client.handshake();

        // Parse error (-32700)
        client.send_raw_line("{invalid json");
        let parse_err = client.read_response();
        assert_eq!(parse_err["error"]["code"], -32700);

        // Method not found (-32601)
        let unknown_method = client.request("nonexistent/method", &json!({}));
        assert_eq!(unknown_method["error"]["code"], -32601);

        // Unknown tool (-32602)
        let unknown_tool = client.request("tools/call", &json!({ "name": "does_not_exist" }));
        assert_eq!(unknown_tool["error"]["code"], -32602);

        // Unknown parameter field (-32602 via deny_unknown_fields)
        let bad_arg = client.request(
            "tools/call",
            &json!({
                "name": "check_conflicts",
                "arguments": { "bogus_flag": true }
            }),
        );
        assert_eq!(bad_arg["error"]["code"], -32602);

        // Nested typo inside apply_resolutions (e.g. camelCase expectedHash) must fail
        // with -32602 instead of silently bypassing the expected_hash guard
        let nested_typo = client.request(
            "tools/call",
            &json!({
                "name": "apply_resolutions",
                "arguments": {
                    "files": [{
                        "path": txt_file.to_str().unwrap(),
                        "resolutions": [{
                            "hunk_id": 0,
                            "expectedHash": "deadbeefdeadbeef",
                            "strategy": "left"
                        }]
                    }]
                }
            }),
        );
        assert_eq!(nested_typo["error"]["code"], -32602);
        assert_eq!(std::fs::read_to_string(&txt_file).unwrap(), conflict);

        // proposals_path colliding with a conflicted source file is rejected safely
        let colliding_proposals = client.call_tool(
            "apply_resolutions",
            &json!({
                "files": [{
                    "path": txt_file.to_str().unwrap(),
                    "resolutions": [{ "hunk_id": 0, "strategy": "left" }]
                }],
                "proposals_path": txt_file.to_str().unwrap()
            }),
        );
        assert_eq!(colliding_proposals["isError"], true);
        assert_eq!(std::fs::read_to_string(&txt_file).unwrap(), conflict);

        // ast_merge_conflicts with partial=false fails without modifying disk
        let ast_fail = client.call_tool(
            "ast_merge_conflicts",
            &json!({
                "files": [txt_file.to_str().unwrap()],
                "partial": false
            }),
        );
        assert_eq!(ast_fail["isError"], true);
        assert_eq!(std::fs::read_to_string(&txt_file).unwrap(), conflict);

        // Manual content containing conflict markers is rejected with isError: true
        let bad_manual = client.call_tool(
            "apply_resolutions",
            &json!({
                "files": [{
                    "path": txt_file.to_str().unwrap(),
                    "resolutions": [{
                        "hunk_id": 0,
                        "strategy": "manual",
                        "content": "<<<<<<< HEAD\nbad\n=======\nstill bad\n>>>>>>> branch"
                    }]
                }]
            }),
        );
        assert_eq!(bad_manual["isError"], true);
        assert_eq!(std::fs::read_to_string(&txt_file).unwrap(), conflict);

        client.finish();
    }

    #[test]
    fn list_and_inspect_work_consistently_from_subdirectory() {
        let repo = init_git_repo_with_conflicts();
        let sub_dir = repo.path().join("src");
        let mut client = McpClient::spawn(&sub_dir);
        client.handshake();

        let listed = client.call_tool_json("list_conflicts", &json!({ "vcs": "git" }));
        let mut files: Vec<&str> = listed["conflicted_files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        files.sort_unstable();
        assert_eq!(files, vec!["config.ts", "lib.rs"]);

        // Passing list_conflicts output directly into inspect_conflicts succeeds from `src/`
        let inspected = client.call_tool_json("inspect_conflicts", &json!({ "files": files }));
        assert_eq!(inspected["files"].as_array().unwrap().len(), 2);

        client.finish();
    }

    fn build_right_resolutions(remaining: &[Value]) -> Vec<Value> {
        remaining
            .iter()
            .map(|f| {
                let resolutions: Vec<Value> = f["hunks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|h| {
                        json!({
                            "hunk_id": h["id"],
                            "expected_hash": h["content_hash"],
                            "strategy": "right"
                        })
                    })
                    .collect();
                json!({ "path": f["file"], "resolutions": resolutions })
            })
            .collect()
    }

    #[test]
    fn compound_two_call_ast_merge_and_apply_workflow_over_stdio() {
        let repo = init_git_repo_with_conflicts();
        let mut client = McpClient::spawn(repo.path());
        client.handshake();

        // dry_run previews remaining_files without touching disk; inspect_remaining=false omits it
        let rs_before = std::fs::read_to_string(repo.path().join("src/lib.rs")).unwrap();
        let dry = client.call_tool_json(
            "ast_merge_conflicts",
            &json!({ "vcs": "git", "dry_run": true }),
        );
        assert!(dry["remaining_files"].is_array());
        assert_eq!(
            std::fs::read_to_string(repo.path().join("src/lib.rs")).unwrap(),
            rs_before
        );
        let no_inspect = client.call_tool_json(
            "ast_merge_conflicts",
            &json!({ "vcs": "git", "dry_run": true, "inspect_remaining": false }),
        );
        assert!(no_inspect.get("remaining_files").is_none());

        // Call 1: compound ast_merge_conflicts (defaults: partial=true, inspect_remaining=true, context_lines=8)
        let ast_run = client.call_tool_json("ast_merge_conflicts", &json!({ "vcs": "git" }));
        let remaining = ast_run["remaining_files"].as_array().unwrap();
        assert_eq!(remaining.len(), 2);

        #[cfg(feature = "ast-rust")]
        {
            let rs_rem = remaining
                .iter()
                .find(|f| norm_path(f["file"].as_str().unwrap()) == "src/lib.rs")
                .unwrap();
            assert_eq!(rs_rem["hunks"].as_array().unwrap().len(), 1);
            assert_eq!(rs_rem["hunks"][0]["id"], 0);
        }

        // Call 2: pass remaining_files hashes straight into apply_resolutions
        let applied = client.call_tool_json(
            "apply_resolutions",
            &json!({
                "vcs": "git",
                "files": build_right_resolutions(remaining),
                "fail_on_ambiguous": true
            }),
        );
        assert_eq!(applied["remaining_repo_conflicts"]["total_conflicts"], 0);
        assert_eq!(applied["remaining_repo_conflicts"]["files"], json!([]));
        assert!(std::fs::read_to_string(repo.path().join("src/lib.rs"))
            .unwrap()
            .ends_with('\n'));
        assert!(std::fs::read_to_string(repo.path().join("src/config.ts"))
            .unwrap()
            .ends_with('\n'));

        client.finish();
    }

    #[test]
    fn mcp_inspect_defaults_to_8_context_lines_and_include_scope() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ledger.rs");
        std::fs::write(
            &file,
            "\
pub fn calculate_fee(amount: i64) -> i64 {
    let l1 = 1;
    let l2 = 2;
    let l3 = 3;
    let l4 = 4;
    let l5 = 5;
    let l6 = 6;
    let l7 = 7;
    let l8 = 8;
<<<<<<< HEAD
    amount + l1 + l2 + l3 + l4 + l5 + l6 + l7 + l8
=======
    amount * 2 + l1 + l2 + l3 + l4 + l5 + l6 + l7 + l8
>>>>>>> branch
}
",
        )
        .unwrap();

        let mut client = McpClient::spawn(dir.path());
        client.handshake();

        // Calling inspect_conflicts without context_lines or include_scope inherits defaults (8 and true)
        let inspected = client.call_tool_json(
            "inspect_conflicts",
            &json!({ "files": [file.to_str().unwrap()] }),
        );
        let hunk = &inspected["files"][0]["hunks"][0];
        assert_eq!(hunk["context"]["before"].as_array().unwrap().len(), 8);
        #[cfg(feature = "ast-rust")]
        {
            assert_eq!(hunk["scope"]["symbol"], "calculate_fee");
            assert_eq!(
                hunk["scope"]["signature"],
                "pub fn calculate_fee(amount: i64) -> i64"
            );
            assert_eq!(hunk["scope"]["start_line"], 1);
            assert_eq!(hunk["scope"]["end_line"], 15);
        }

        // Explicitly setting include_scope: false omits scope
        let without_scope = client.call_tool_json(
            "inspect_conflicts",
            &json!({ "files": [file.to_str().unwrap()], "include_scope": false }),
        );
        assert!(without_scope["files"][0]["hunks"][0].get("scope").is_none());

        // ast_merge_conflicts (dry_run) also emits scope on remaining_files by default and respects include_scope: false
        let ast_with_scope = client.call_tool_json(
            "ast_merge_conflicts",
            &json!({ "files": [file.to_str().unwrap()], "dry_run": true }),
        );
        #[cfg(feature = "ast-rust")]
        assert_eq!(
            ast_with_scope["remaining_files"][0]["hunks"][0]["scope"]["symbol"],
            "calculate_fee"
        );
        #[cfg(not(feature = "ast-rust"))]
        let _ = ast_with_scope;

        let ast_without_scope = client.call_tool_json(
            "ast_merge_conflicts",
            &json!({
                "files": [file.to_str().unwrap()],
                "dry_run": true,
                "include_scope": false
            }),
        );
        assert!(ast_without_scope["remaining_files"][0]["hunks"][0]
            .get("scope")
            .is_none());

        client.finish();
    }
}
