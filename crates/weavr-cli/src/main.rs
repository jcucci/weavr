//! weavr CLI - Command-line interface for merge conflict resolution
//!
//! This binary provides:
//! - Interactive mode (launches TUI)
//! - Headless mode (applies rules automatically)
//! - File discovery and orchestration

#![forbid(unsafe_code)]

mod check;
mod cli;
mod config;
mod discovery;
mod error;
mod headless;
mod init;
mod inspect;
mod merge_driver;
mod output;
mod proposals;
mod resolve;
mod tui;

use clap::Parser;

use cli::{Cli, OutputFormat};
use config::WeavrConfig;
use error::{exit_codes, CliError};

/// Runs `jj squash` in the repo root when squash-after-resolve is enabled.
#[cfg(feature = "jj")]
fn run_jj_squash(backend: &dyn weavr_vcs::VcsBackend) {
    run_jj_squash_impl(backend, false);
}

/// Runs `jj squash` without printing success messages (for JSON mode).
#[cfg(feature = "jj")]
fn run_jj_squash_quiet(backend: &dyn weavr_vcs::VcsBackend) {
    run_jj_squash_impl(backend, true);
}

#[cfg(feature = "jj")]
fn run_jj_squash_impl(backend: &dyn weavr_vcs::VcsBackend, quiet: bool) {
    if backend.name() != "jj" {
        return;
    }
    let root = backend.root();
    match std::process::Command::new("jj")
        .arg("squash")
        .current_dir(root)
        .output()
    {
        Ok(output) if output.status.success() => {
            if !quiet {
                println!("jj: squashed resolved changes");
            }
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            eprintln!("jj squash failed: {stderr}");
        }
        Err(e) => {
            eprintln!("jj squash failed: {e}");
        }
    }
}

#[allow(clippy::too_many_lines)]
fn run(cli: &Cli) -> Result<i32, CliError> {
    let format = cli.format;

    // Handle subcommands first
    if let Some(ref command) = cli.command {
        match command {
            cli::Command::MergeDriver(args) => {
                let raw_config = config::load_config(cli.config.as_deref())?;
                let cfg = WeavrConfig::from_raw(&raw_config)?;
                #[cfg(any(feature = "ast", feature = "ai"))]
                let effective_strategy = merge_driver::resolve_strategy(args.strategy, &cfg);

                #[cfg(feature = "ast")]
                let ast_strategy;
                #[cfg(feature = "ast")]
                let ast_handle = if effective_strategy == cli::Strategy::Ast {
                    if cfg.ast.enabled {
                        ast_strategy = tui::build_ast_strategy(&cfg.ast);
                        headless::AstHandle::some(&ast_strategy)
                    } else {
                        headless::AstHandle::disabled()
                    }
                } else {
                    headless::AstHandle::none()
                };
                #[cfg(not(feature = "ast"))]
                let ast_handle = headless::AstHandle::none();

                #[cfg(feature = "ai")]
                let ai_built;
                #[cfg(feature = "ai")]
                let ai_handle = if effective_strategy == cli::Strategy::Ai {
                    ai_built = validate_and_build_ai(&cfg.ai)?;
                    headless::AiHandle::some(&ai_built.1, &ai_built.0)
                } else {
                    headless::AiHandle::none()
                };
                #[cfg(not(feature = "ai"))]
                let ai_handle = headless::AiHandle::none();

                return merge_driver::run(args, &cfg, &ast_handle, &ai_handle);
            }
            cli::Command::Init(args) => {
                return init::run(args);
            }
            cli::Command::Inspect(args) => {
                #[cfg(feature = "ast")]
                let cfg = if args.include_ast_preview {
                    let raw_config = config::load_config(cli.config.as_deref())?;
                    Some(WeavrConfig::from_raw(&raw_config)?)
                } else {
                    None
                };
                #[cfg(not(feature = "ast"))]
                let cfg: Option<WeavrConfig> = None;
                return inspect::run(args, cfg.as_ref());
            }
            cli::Command::Resolve(args) => {
                let raw_config = config::load_config(cli.config.as_deref())?;
                let cfg = WeavrConfig::from_raw(&raw_config)?;
                return resolve::run(args, &cfg);
            }
        }
    }

    // Reject --format=json in TUI mode (no --list, --check, or --headless)
    if format == OutputFormat::Json && !cli.list && !cli.check && !cli.headless {
        return Err(CliError::InvalidArgs(
            "--format=json is not supported in TUI mode; use --list, --check, or --headless"
                .to_string(),
        ));
    }

    let backend = discovery::discover_backend(cli.vcs);

    // Mode: List conflicted files
    if cli.list {
        let backend = backend
            .as_deref()
            .ok_or(CliError::Vcs(weavr_vcs::VcsError::NotInRepo))?;
        discovery::list_conflicted_files(backend, format)?;
        return Ok(exit_codes::SUCCESS);
    }

    // Mode: Check for conflicts
    if cli.check {
        let files = if cli.files.is_empty() {
            let backend = backend
                .as_deref()
                .ok_or(CliError::Vcs(weavr_vcs::VcsError::NotInRepo))?;
            discovery::discover_conflicted_files(backend)?
        } else {
            cli.files.clone()
        };

        let results: Vec<check::CheckResult> = files
            .iter()
            .map(|p| check::check_file(p))
            .collect::<Result<_, _>>()?;
        let has_conflicts = results.iter().any(|r| r.conflict_count > 0);

        if !cli.quiet {
            if results.is_empty() {
                match format {
                    OutputFormat::Json => {
                        let json = output::JsonCheckOutput {
                            files: vec![],
                            total_conflicts: 0,
                        };
                        output::print_json(&json)?;
                    }
                    OutputFormat::Text => println!("No conflicted files found"),
                }
            } else {
                check::print_summary(&results, format)?;
            }
        }

        return Ok(if has_conflicts {
            exit_codes::UNRESOLVED
        } else {
            exit_codes::SUCCESS
        });
    }

    // Load and resolve configuration (layers 1-4)
    let raw_config = config::load_config(cli.config.as_deref())?;
    let mut config = WeavrConfig::from_raw(&raw_config)?;

    // Layer 5: CLI flag overrides
    if let Some(ref theme_name) = cli.theme {
        config.theme =
            weavr_tui::theme::ThemeChoice::Builtin(config::parse_theme_name(theme_name)?);
    }
    if let Some(strategy) = cli.strategy {
        config.default_strategy = strategy;
    }
    if cli.dedupe {
        config.deduplicate = true;
    }
    if cli.fail_on_ambiguous {
        config.fail_on_ambiguous = true;
    }
    if cli.auto_stage {
        config.auto_stage = true;
    }
    if cli.no_stage {
        config.auto_stage = false;
        config.stage_prompt = false;
    }

    if backend.is_none() && (config.auto_stage || config.stage_prompt) {
        eprintln!("weavr: VCS backend not found, staging disabled");
    }

    // Mode: Interactive (TUI) with external proposals
    if let Some(ref proposals_path) = cli.proposals {
        let from_stdin = proposals_path.as_os_str() == "-";
        let loaded = proposals::load_proposals(proposals_path, &cli.files, &config)?;
        let results = tui::process_proposal_files(
            loaded,
            from_stdin,
            &config,
            raw_config.keybindings.as_ref(),
        )?;
        return finalize_tui_results(&results, &config, backend.as_deref());
    }

    // Resolve which files to process
    let files = discovery::resolve_files(cli.files.clone(), backend.as_deref())?;

    // Mode: Headless
    if cli.headless {
        let strategy = config.default_strategy;

        // Build AST handle for headless mode
        #[cfg(feature = "ast")]
        let ast_strategy;
        #[cfg(feature = "ast")]
        let ast_handle = if config.ast.enabled {
            ast_strategy = tui::build_ast_strategy(&config.ast);
            headless::AstHandle::some(&ast_strategy)
        } else {
            headless::AstHandle::disabled()
        };
        #[cfg(not(feature = "ast"))]
        let ast_handle = headless::AstHandle::none();

        // Build AI handle for headless mode
        #[cfg(feature = "ai")]
        let ai_built;
        #[cfg(feature = "ai")]
        let ai_handle = if strategy == cli::Strategy::Ai {
            ai_built = validate_and_build_ai(&config.ai)?;
            headless::AiHandle::some(&ai_built.1, &ai_built.0)
        } else {
            headless::AiHandle::none()
        };
        #[cfg(not(feature = "ai"))]
        let ai_handle = headless::AiHandle::none();

        let is_json = format == OutputFormat::Json;
        let mut json_results: Vec<output::JsonHeadlessFile> = Vec::new();
        let mut any_unresolved = false;

        let strategy_name = match strategy {
            cli::Strategy::Left => "left",
            cli::Strategy::Right => "right",
            cli::Strategy::Both => "both",
            cli::Strategy::Ast => "ast",
            cli::Strategy::Ai => "ai",
        };

        let ambiguity = if cli.partial {
            headless::AmbiguityPolicy::PreserveMarkers
        } else if let Some(fallback) = cli.fallback_strategy {
            headless::AmbiguityPolicy::Fallback(fallback)
        } else if config.fail_on_ambiguous {
            headless::AmbiguityPolicy::Fail
        } else {
            headless::AmbiguityPolicy::DefaultLeft
        };

        // Process all files before writing so errors (such as --fail-on-ambiguous)
        // never leave earlier files partially modified on disk.
        let mut results = Vec::with_capacity(files.len());
        for path in &files {
            results.push(headless::process_file(
                path,
                strategy,
                config.deduplicate,
                &ast_handle,
                &ai_handle,
                ambiguity,
            )?);
        }

        for result in &results {
            let is_partial = result.is_partial();
            if is_partial {
                any_unresolved = true;
            }
            let written = !cli.dry_run;

            if is_json {
                json_results.push(output::JsonHeadlessFile {
                    path: result.path.clone(),
                    hunks_resolved: result.hunks_resolved,
                    unresolved_hunks: result.unresolved_hunks.clone(),
                    strategy: strategy_name.to_string(),
                    written,
                    hunks: result
                        .hunk_metadata
                        .iter()
                        .map(output::JsonHunkResult::from)
                        .collect(),
                });
                // Still write the file (or skip for dry-run), just suppress text output
                if written {
                    std::fs::write(&result.path, &result.output)?;
                }
            } else {
                headless::write_or_print(result, cli.dry_run)?;
            }

            if config.auto_stage && !cli.dry_run && !is_partial {
                if let Some(ref backend) = backend {
                    match backend.stage_file(&result.path) {
                        Ok(()) => {
                            if !is_json {
                                println!("{}: staged", result.path.display());
                            }
                        }
                        Err(e) => eprintln!("{}: staging failed: {e}", result.path.display()),
                    }
                }
            }
        }

        if is_json {
            output::print_json(&output::JsonHeadlessOutput {
                results: json_results,
            })?;
        }

        if any_unresolved {
            return Ok(exit_codes::UNRESOLVED);
        }

        #[cfg(feature = "jj")]
        if config.squash_after_resolve {
            if let Some(ref backend) = backend {
                if is_json {
                    // Still squash, but suppress stdout message
                    run_jj_squash_quiet(backend.as_ref());
                } else {
                    run_jj_squash(backend.as_ref());
                }
            }
        }

        return Ok(exit_codes::SUCCESS);
    }

    // Mode: Interactive (TUI)
    let results = tui::process_files(&files, &config, raw_config.keybindings.as_ref())?;
    finalize_tui_results(&results, &config, backend.as_deref())
}

/// Writes reviewed TUI results to disk, stages if requested, and returns the exit code.
fn finalize_tui_results(
    results: &[tui::TuiResult],
    config: &WeavrConfig,
    backend: Option<&dyn weavr_vcs::VcsBackend>,
) -> Result<i32, CliError> {
    let mut any_unresolved = false;

    for result in results {
        if let Some(ref content) = result.content {
            if result.total_hunks == 0 && result.hunks_resolved == 0 {
                // Clean file — never overwrite on disk or auto-stage untouched files
                println!("{}: unchanged (0 conflicts)", result.path.display());
                continue;
            }

            std::fs::write(&result.path, content)?;

            if result.is_partial {
                // Partial write — conflict markers remain
                let remaining = result.total_hunks - result.hunks_resolved;
                println!(
                    "{}: saved with {} unresolved hunks (markers preserved)",
                    result.path.display(),
                    remaining
                );
                any_unresolved = true;
                // Do NOT auto-stage — file still has conflict markers
            } else {
                println!(
                    "{}: {} hunks resolved",
                    result.path.display(),
                    result.hunks_resolved
                );

                let should_stage = config.auto_stage || result.stage_requested;
                if should_stage {
                    if let Some(backend) = backend {
                        match backend.stage_file(&result.path) {
                            Ok(()) => println!("{}: staged", result.path.display()),
                            Err(e) => eprintln!("{}: staging failed: {e}", result.path.display()),
                        }
                    } else if result.stage_requested {
                        eprintln!(
                            "{}: staging requested but VCS backend not available",
                            result.path.display()
                        );
                    }
                }
            }
        } else {
            any_unresolved = true;
            let unresolved = result.total_hunks - result.hunks_resolved;
            if unresolved == 0 {
                eprintln!("{}: quit without saving", result.path.display());
            } else {
                eprintln!(
                    "{}: exited with {unresolved}/{} hunks unresolved",
                    result.path.display(),
                    result.total_hunks
                );
            }
        }
    }

    if any_unresolved {
        Ok(exit_codes::UNRESOLVED)
    } else {
        #[cfg(feature = "jj")]
        if config.squash_after_resolve {
            if let Some(backend) = backend {
                run_jj_squash(backend);
            }
        }
        Ok(exit_codes::SUCCESS)
    }
}

/// Validates AI config and builds the async runtime + AI provider.
#[cfg(feature = "ai")]
fn validate_and_build_ai(
    ai_config: &weavr_ai::AiConfig,
) -> Result<(tokio::runtime::Runtime, weavr_ai::AiStrategy), CliError> {
    if !ai_config.enabled {
        return Err(CliError::InvalidArgs(
            "--strategy=ai requires [ai] enabled=true in config".into(),
        ));
    }
    let runtime = tokio::runtime::Runtime::new()
        .map_err(|e| CliError::InvalidArgs(format!("failed to create async runtime: {e}")))?;
    let strategy = build_ai_provider(ai_config)?;
    Ok((runtime, strategy))
}

/// Builds an `AiStrategy` from the AI configuration.
#[cfg(feature = "ai")]
fn build_ai_provider(ai_config: &weavr_ai::AiConfig) -> Result<weavr_ai::AiStrategy, CliError> {
    let provider_name = ai_config.provider.as_deref().unwrap_or("claude");

    let provider: Box<dyn weavr_ai::AiProvider> = match provider_name {
        #[cfg(feature = "ai-claude")]
        "claude" => Box::new(weavr_ai::providers::ClaudeProvider::with_timeout(
            &ai_config.claude,
            ai_config.timeout,
        )?),
        #[cfg(feature = "ai-openai")]
        "openai" => Box::new(weavr_ai::providers::OpenAiProvider::with_timeout(
            &ai_config.openai,
            ai_config.timeout,
        )?),
        #[cfg(feature = "ai-local")]
        "local" => Box::new(weavr_ai::providers::LocalProvider::new(&ai_config.local)?),
        other => {
            return Err(CliError::InvalidArgs(format!(
                "unknown AI provider '{other}' (available providers depend on compiled features)"
            )));
        }
    };

    Ok(weavr_ai::AiStrategy::new(provider, ai_config.clone()))
}

fn main() {
    let cli = Cli::parse();

    // Determine the effective format — subcommands may have their own format
    let effective_format = match &cli.command {
        Some(cli::Command::MergeDriver(args)) => args.format,
        Some(cli::Command::Resolve(args)) => args.format,
        Some(cli::Command::Inspect(_)) => OutputFormat::Json,
        _ => cli.format,
    };

    let exit_code = match run(&cli) {
        Ok(code) => code,
        Err(e) => {
            if effective_format == OutputFormat::Json {
                output::print_json_error(&e.to_string());
            } else {
                eprintln!("weavr: {e}");
            }
            e.exit_code()
        }
    };

    std::process::exit(exit_code);
}
