//! Read a remote machine the way the app does, and print aggregates only.
//!
//! ```text
//! cargo run -p codenotch-analytics --example remote_check -- <ssh host>
//! ```
//!
//! Runs real rounds over SSH (the system OpenSSH client, BatchMode, nothing installed or
//! written on the server) until the server has nothing more, with the cache in a temporary
//! folder (deleted at the end; the app's data folder is never touched), then a second pass to
//! show an incremental read's time and that the totals do not change. Prints counts, tokens
//! and costs per CLI / model only: no path, project, host or id.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::AtomicBool;

use codenotch_analytics::cache::{Cache, Tokens};
use codenotch_analytics::remote::{self, RemoteCache, RoundOptions, SshTransport};
use codenotch_analytics::report::{self, cost_of, RemoteSource};
use codenotch_analytics::PriceTable;
use codenotch_core::{Config, Env, Lang};

/// Tokens and cost per (cli, model) over every cached bucket at or after `from`.
fn sums(
    cache: &RemoteCache,
    prices: &PriceTable,
    from: i64,
) -> BTreeMap<(String, String), (Tokens, f64, u64)> {
    let mut out: BTreeMap<(String, String), (Tokens, f64, u64)> = BTreeMap::new();
    for e in cache.files.values() {
        for b in e.buckets.iter().filter(|b| b.hour >= from) {
            let t = b.counted_tokens();
            let row = out.entry((b.cli.clone(), b.model.clone())).or_default();
            row.0.add(&t);
            match prices.rates(&b.model) {
                Some(r) => row.1 += cost_of(&t, &r),
                None => row.2 += t.total(),
            }
        }
    }
    out
}

fn print_sums(title: &str, rows: &BTreeMap<(String, String), (Tokens, f64, u64)>) {
    println!("\n{title}");
    if rows.is_empty() {
        println!("  (no usage)");
        return;
    }
    let mut per_cli: BTreeMap<&str, (u64, f64, u64)> = BTreeMap::new();
    for ((cli, model), (t, cost, unpriced)) in rows {
        println!(
            "  {cli:<6} {model:<34} in {:>13}  out {:>12}  cache r {:>14}  cache w {:>13}  ${cost:>10.2}{}",
            t.input,
            t.output,
            t.cache_read,
            t.cache_write,
            if *unpriced > 0 {
                format!("  (+{unpriced} unpriced)")
            } else {
                String::new()
            }
        );
        let c = per_cli.entry(cli.as_str()).or_default();
        c.0 += t.total();
        c.1 += cost;
        c.2 += unpriced;
    }
    for (cli, (tokens, cost, unpriced)) in per_cli {
        println!("  = {cli:<6} {tokens:>15} tokens  ${cost:>10.2}  unpriced tokens {unpriced}");
    }
}

fn main() {
    let Some(host) = std::env::args().nth(1) else {
        eprintln!("usage: cargo run -p codenotch-analytics --example remote_check -- <ssh host>");
        std::process::exit(2);
    };
    if codenotch_core::validate_ssh_host(&host).is_err() {
        eprintln!(
            "{}",
            codenotch_core::RemoteErrorKind::InvalidHost.message(Lang::En)
        );
        std::process::exit(2);
    }
    let env = Env::system();
    let transport = SshTransport::new(&env);
    let dir = tempfile::tempdir().expect("temp folder");
    let path = dir.path().join("analytics-remote-check.json");
    let config = Config::default();
    let now = codenotch_core::now_secs();
    let days = report::period_days(&config.settings);
    let since = now - (i64::from(codenotch_core::analytics::fact_days(days)) + 1) * 86_400;
    let cancel = AtomicBool::new(false);
    let options = RoundOptions::default();
    let prices = PriceTable::builtin();

    let mut cache = RemoteCache::new("check");
    let (mut malformed, mut long, mut errors, mut skipped) = (0u64, 0u64, 0u32, 0u32);
    let mut files = 0u32;
    let mut python = String::new();
    let mut rounds = 0;
    println!("First read (budget {} s per round):", options.budget_secs);
    loop {
        rounds += 1;
        let r = remote::read_round(&transport, &host, &mut cache, since, &options, &cancel);
        let p = &r.report;
        println!(
            "  round {rounds}: {:>6.1} s, {:>9} KiB received, {:>4} file(s) read ({} restarted), {} line(s){}",
            p.elapsed_ms as f64 / 1000.0,
            p.bytes / 1024,
            p.committed,
            p.restarted,
            p.lines,
            if p.more { ", more" } else { "" }
        );
        malformed += p.malformed;
        long += p.long_lines;
        errors += p.server_errors;
        skipped = skipped.max(p.skipped_zst);
        files = files.max(p.files);
        if !p.python.is_empty() {
            python = format!("{} (zstd: {})", p.python, p.zstd);
        }
        if let Err(e) = cache.save(&path) {
            eprintln!("  cache not saved in the temp folder: {}", e.kind());
        }
        if let Some(e) = r.error {
            println!("  error: {} — {}", e.kind.id(), e.kind.message(Lang::En));
            if cache.files.is_empty() {
                std::process::exit(1);
            }
            break;
        }
        if !p.more || rounds >= 200 {
            break;
        }
    }
    cache.prune(since);
    println!("\nServer python: {python}");
    println!(
        "Candidate files (modified within {} days): {files}",
        (now - since) / 86_400
    );
    let (mut claude, mut codex) = (0, 0);
    for (key, e) in &cache.files {
        if e.buckets.iter().all(|b| b.tokens.is_empty()) {
            continue;
        }
        if key.starts_with("claude:") {
            claude += 1;
        } else {
            codex += 1;
        }
    }
    println!("Sessions with usage: claude {claude}, codex {codex}");
    println!(
        "Skipped compressed rollouts: {skipped}; malformed lines: {malformed}; over-long lines: {long}; unreadable files: {errors}"
    );

    // The figures the app would show for the default period (this machine alone).
    let empty = Cache::empty();
    let remotes = [RemoteSource {
        machine: "remote",
        same_plans: true,
        files: &cache.files,
    }];
    let rep = report::build_with(
        &empty,
        &remotes,
        &prices,
        &config,
        &HashMap::new(),
        now,
        &chrono::Local,
    );
    let week = sums(&cache, &prices, rep.period_start);
    print_sums(&format!("Last {days} days (local midnight to now):"), &week);
    let all = sums(&cache, &prices, i64::MIN);
    print_sums("Everything in the horizon:", &all);
    println!(
        "\nReport check: {} tokens, ${:.2} over {days} days ({} unpriced tokens)",
        rep.total.tokens.total(),
        rep.total.cost_usd,
        rep.total.unpriced_tokens
    );

    // Second pass: an incremental read.
    let reloaded = RemoteCache::load(&path, "check");
    let mut again = reloaded;
    let r = remote::read_round(&transport, &host, &mut again, since, &options, &cancel);
    again.prune(since);
    println!(
        "\nIncremental read: {:.1} s, {} KiB received, {} file(s) read{}",
        r.report.elapsed_ms as f64 / 1000.0,
        r.report.bytes / 1024,
        r.report.committed,
        match &r.error {
            Some(e) => format!(", error: {}", e.kind.id()),
            None => String::new(),
        }
    );
    let after = sums(&again, &prices, i64::MIN);
    let same = after
        .iter()
        .zip(all.iter())
        .all(|(a, b)| a.0 == b.0 && a.1 .0 == b.1 .0)
        && after.len() == all.len();
    println!(
        "Totals unchanged by the second pass: {}",
        if same {
            "yes".to_string()
        } else {
            "no (sessions still being written on the server grow between the passes)".to_string()
        }
    );
}
