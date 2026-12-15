//! `cyst logs` — journalctl wrapper with unit resolution, picker-first
//! fallback, diagnostics, and pager integration.

use std::{
    io::{self, IsTerminal, Write},
    process::Stdio,
    sync::Arc,
};

use anyhow::{Context, Result};

use crate::{
    backend::{
        Backend,
        journal::{self, JournalQuery, JournalSource},
        model::ScopeFilter,
        resolve::ResolveMode,
    },
    cli::{GlobalOpts, exec},
    config::{AppConfig, LogColorLevel},
    pager,
};

#[derive(Debug, Clone, Default)]
pub struct LogsOptions {
    pub unit: Option<String>,
    pub lines: Option<usize>,
    pub follow: bool,
    pub boot: Option<i32>,
    pub priority: Option<String>,
    pub grep: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub all: bool,
    pub kernel: bool,
    pub extra_args: Vec<String>,
}

pub async fn run(
    opts: GlobalOpts,
    cfg: AppConfig,
    args: LogsOptions,
    backend: Arc<Backend>,
) -> Result<i32> {
    let scope = exec::scope_filter(&opts, &cfg);

    let source = if args.all {
        let journal_scope = match scope {
            ScopeFilter::System => Some(crate::backend::model::UnitScope::System),
            ScopeFilter::User => Some(crate::backend::model::UnitScope::User),
            ScopeFilter::All => None,
        };
        JournalSource::All(journal_scope)
    } else if args.kernel {
        JournalSource::Kernel
    } else {
        let unit = if let Some(query) = args.unit.clone() {
            let records = match exec::fetch_records(&backend, scope).await {
                Ok(records) => records,
                Err(err) => {
                    eprintln!("cyst: failed to load units: {err:#}");
                    return Ok(1);
                }
            };
            match exec::resolve_queries(&records, &[query], scope, ResolveMode::Mutating) {
                Ok(mut ids) => match ids.pop() {
                    Some(id) => id,
                    None => return Ok(0),
                },
                Err(failure) => return Ok(exec::print_resolve_failure(failure)),
            }
        } else {
            let mm_cfg = exec::load_mm_cfg(&cfg);
            let Some(selected) =
                crate::tui::run_picker(opts.clone(), cfg.clone(), mm_cfg, None, backend.clone())
                    .await?
            else {
                return Ok(0);
            };
            match selected.into_iter().next() {
                Some(id) => id,
                None => return Ok(0),
            }
        };
        JournalSource::Unit(unit)
    };

    let query = JournalQuery {
        source,
        lines: args.lines.unwrap_or(cfg.logs.initial_lines),
        boot: args.boot,
        priority: args.priority,
        grep: args.grep,
        since: args.since,
        until: args.until,
    };

    let mut journal_args = journal::journal_pager_args(&query, args.follow, false);
    journal_args.extend(args.extra_args.iter().cloned());
    let systemd_colors = cfg.logs.color_level == LogColorLevel::Systemd;

    if args.follow {
        return follow(&backend, &journal_args, systemd_colors).await;
    }
    run_once(&backend, &query, &journal_args, systemd_colors).await
}

async fn follow(backend: &Backend, args: &[String], systemd_colors: bool) -> Result<i32> {
    if io::stdout().is_terminal() {
        let mut command = journal::journal_command(backend, args, systemd_colors);
        command.stdout(Stdio::piped());
        let child = command.spawn().context("Failed to run journalctl")?;
        match pager::page_child_streaming(child).context("Failed to page journalctl output")? {
            true => Ok(0),
            false => Ok(1),
        }
    } else {
        // Raw passthrough when piped.
        let mut command = journal::journal_tokio_command(backend, args, systemd_colors);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        let status = command.status().await.context("Failed to run journalctl")?;
        Ok(status
            .code()
            .unwrap_or(if status.success() { 0 } else { 1 }))
    }
}

async fn run_once(
    backend: &Backend,
    query: &JournalQuery,
    args: &[String],
    systemd_colors: bool,
) -> Result<i32> {
    let output = journal::journal_tokio_command(backend, args, systemd_colors)
        .output()
        .await
        .context("Failed to run journalctl")?;
    let code = output.status.code().unwrap_or(1);
    let tty = io::stdout().is_terminal();

    if !tty {
        // Raw passthrough when piped.
        {
            let mut stdout = io::stdout().lock();
            stdout.write_all(&output.stdout)?;
            stdout.flush()?;
        }
        if !output.stderr.is_empty() {
            let mut stderr = io::stderr().lock();
            stderr.write_all(&output.stderr)?;
            stderr.flush()?;
        }
        return Ok(code);
    }

    if output.stdout.is_empty() {
        if let JournalSource::Unit(unit) = &query.source {
            let diagnostic = journal::diagnose_missing_logs(backend, unit).await;
            pager::page_text(&diagnostic.message_for(backend.remote_host()), false)?;
            return Ok(code);
        }
        if !output.stderr.is_empty() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let diagnostic = journal::parse_journalctl_error(&stderr);
            pager::page_text(&diagnostic.message_for(backend.remote_host()), false)?;
            return Ok(code);
        }
        return Ok(code);
    }

    let text = String::from_utf8_lossy(&output.stdout);
    pager::page_text(&text, false)?;
    Ok(code)
}
