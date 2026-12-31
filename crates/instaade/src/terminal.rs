//! Keep transient UI on stderr and leave redirected output and JSON alone.
use console::{Key, Term, measure_text_width, style, truncate_str};
use indicatif::{ProgressBar, ProgressStyle};
use serde_json::Value;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

pub fn available() -> bool {
    io::stdout().is_terminal()
        && io::stderr().is_terminal()
        && std::env::var("TERM").as_deref() != Ok("dumb")
}

// Names come from the server. A control character must never become a terminal instruction, and
// a direction mark must not change the order of what the line says.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

fn field<'a>(row: &'a Value, name: &str) -> &'a str {
    row[name].as_str().unwrap_or("-")
}

fn count(n: usize, unit: &str) -> String {
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

pub struct Loading {
    bar: ProgressBar,
    start: Instant,
    pub pretty: bool,
}

impl Loading {
    pub fn new(json: bool, progress: bool) -> Self {
        let pretty = !json && available();
        let bar = if pretty && progress {
            let b = ProgressBar::new_spinner()
                .with_style(ProgressStyle::with_template("  {spinner:.cyan}  {wide_msg}").unwrap())
                .with_message("Finding accounts…");
            b.tick();
            b.enable_steady_tick(Duration::from_millis(90));
            b
        } else {
            ProgressBar::hidden()
        };
        Self {
            bar,
            start: Instant::now(),
            pretty,
        }
    }

    pub fn phase(&self, total: usize, message: &'static str) {
        if total == 0 || self.bar.is_hidden() {
            return;
        }
        let template = if Term::stderr().size().1 >= 56 {
            "  {spinner:.cyan}  {bar:14.cyan/dim}  {pos}/{len}  {wide_msg}  {elapsed_precise:.dim}"
        } else {
            " {spinner:.cyan} {pos}/{len} {wide_msg}"
        };
        self.bar.set_style(
            ProgressStyle::with_template(template)
                .unwrap()
                .progress_chars("━━─"),
        );
        self.bar.set_length(total as u64);
        self.bar.set_position(0);
        self.bar.set_message(message);
        self.bar.force_draw();
    }

    pub fn completed(&self, remaining: Option<&str>) {
        self.bar.inc(1);
        if self.bar.length() == Some(self.bar.position()) {
            self.bar.set_message("Checks complete");
        } else if let Some(last) = remaining {
            self.bar.set_message(format!("Waiting for {}", clean(last)));
        }
    }

    pub fn show_account(&self, email: &str, rows: &[Value]) {
        if !self.pretty || rows.is_empty() {
            return;
        }
        self.bar.suspend(|| {
            let mut sorted: Vec<_> = rows.iter().collect();
            sorted.sort_by_key(|r| {
                (
                    field(r, "org"),
                    field(r, "orgId"),
                    state_rank(r),
                    field(r, "name"),
                )
            });
            let multiple = sorted.first().map(|r| field(r, "orgId"))
                != sorted.last().map(|r| field(r, "orgId"));
            println!(
                "\n  {}  {}",
                style(clean(email)).bold().cyan(),
                style(count(rows.len(), "machine")).dim()
            );
            let mut last = None;
            for r in sorted {
                let org = field(r, "org");
                let workspace = field(r, "orgId");
                if last != Some(workspace) {
                    if multiple || org != email {
                        let heading = if org == email {
                            "Personal"
                        } else if org.is_empty() || org == "-" {
                            "Other workspace"
                        } else {
                            org
                        };
                        println!("    {}", style(clean(heading)).bold());
                    }
                    last = Some(workspace);
                }
                println!("    {}  {}", state_label(r), clean(field(r, "name")));
            }
            let _ = io::stdout().flush();
        });
    }

    pub fn finish(&self) {
        self.bar.finish_and_clear();
    }

    pub fn summary(&self, rows: &[Value], accounts: usize, failed: bool, org: Option<&str>) {
        if rows.is_empty() {
            if failed {
                println!("  No machines returned. Some sign-ins could not be checked.");
            } else if accounts == 0 {
                println!(
                    "  No accounts found. Open InstaADE or run instaade profile login <name>."
                );
            } else if let Some(org) = org {
                println!("  No machines match workspace {}.", clean(org));
            } else {
                println!("  No machines in these accounts.");
            }
            return;
        }
        let running = rows.iter().filter(|r| r["state"] == "running").count();
        let paused = rows
            .iter()
            .filter(|r| matches!(field(r, "state"), "suspended" | "paused"))
            .count();
        let stopped = rows.iter().filter(|r| r["state"] == "stopped").count();
        let other = rows.len() - running - paused - stopped;
        let mut parts = vec![count(rows.len(), "machine"), count(accounts, "account")];
        for (n, label) in [
            (running, "running"),
            (paused, "paused"),
            (stopped, "stopped"),
            (other, "other"),
        ] {
            if n > 0 {
                parts.push(format!("{n} {label}"));
            }
        }
        parts.push(format!("{:.1}s", self.start.elapsed().as_secs_f32()));
        let mark = if failed {
            style("Partial").yellow()
        } else {
            style("✓").green()
        };
        println!("\n  {mark}  {}\n", parts.join("  ·  "));
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        if !self.bar.is_finished() {
            self.finish();
        }
    }
}

fn state_rank(row: &Value) -> u8 {
    match field(row, "state") {
        "running" => 0,
        "suspended" | "paused" => 1,
        "stopped" => 2,
        _ => 3,
    }
}

fn state_label(row: &Value) -> String {
    match state_rank(row) {
        0 => style("● Running  ").green().to_string(),
        1 => style("◐ Paused   ").yellow().to_string(),
        2 => style("○ Stopped  ").dim().to_string(),
        _ => style(format!("· {:<9}", clean(field(row, "state"))))
            .cyan()
            .to_string(),
    }
}

fn matches(row: &Value, query: &str) -> bool {
    query.split_whitespace().all(|word| {
        ["name", "state", "account", "org", "id", "profile"]
            .iter()
            .any(|k| field(row, k).to_lowercase().contains(word))
            || (state_rank(row) == 1 && "paused".contains(word))
    })
}

fn ssh_command(row: &Value) -> Result<String, String> {
    let profile = row["profile"].as_str().unwrap_or("@default");
    crate::profiles::validate_selector(profile)?;
    let id = field(row, "id");
    if !id.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
    {
        return Err("No safe machine ID for this selection".to_owned());
    }
    Ok(format!("instaade --profile {profile} ssh {id}"))
}

// Read one key at a time only on explicit request. No persistent raw mode, no
// alternate screen, and no automatic SSH connections or sandbox wake-ups.
pub fn browse(rows: &[Value]) -> Result<(), String> {
    let term = Term::buffered_stdout();
    let mut query = String::new();
    let mut index: usize = 0;
    let mut ordered: Vec<_> = rows.iter().collect();
    ordered.sort_by_key(|r| (state_rank(r), field(r, "name"), field(r, "account")));
    let err = |e: io::Error| e.to_string();
    loop {
        let (h, w) = term.size();
        let width = usize::from(w.saturating_sub(1)).max(1);
        let limit = usize::from(h.saturating_sub(5)).clamp(1, 12);
        let needle = query.to_lowercase();
        let visible = ordered
            .iter()
            .copied()
            .filter(|row| matches(row, &needle))
            .collect::<Vec<_>>();
        let len = visible.len();
        let mut lines = vec![format!(
            "  {}  {}  {}",
            style("Find").bold().cyan(),
            query,
            style(format!("({len}/{})", rows.len())).dim()
        )];
        if let Some(hit) = visible.get(index) {
            let first = index.saturating_sub(limit - 1);
            for (i, row) in visible.iter().enumerate().skip(first).take(limit) {
                let (arrow, name) = if i == index {
                    (style("›").cyan(), style(clean(field(row, "name"))).bold())
                } else {
                    (style(" "), style(clean(field(row, "name"))))
                };
                lines.push(format!(
                    " {arrow} {}  {name}  {}",
                    state_label(row),
                    style(clean(field(row, "account"))).dim()
                ));
            }
            lines.push(format!(
                "  {}  ·  {}  ·  {}",
                clean(field(hit, "account")),
                clean(field(hit, "org")),
                clean(field(hit, "id"))
            ));
        } else {
            lines.push("  No matches. Backspace to edit.".into());
        }
        lines.push(
            style("  ↑↓ move   Enter show SSH command   Esc exit")
                .dim()
                .to_string(),
        );
        for line in &lines {
            let clipped = if measure_text_width(line) > width {
                truncate_str(line, width, "…").into_owned()
            } else {
                line.clone()
            };
            term.write_line(&clipped).map_err(err)?;
        }
        term.flush().map_err(err)?;
        let key = term.read_key_raw().map_err(err)?;
        term.clear_last_lines(lines.len()).map_err(err)?;
        term.flush().map_err(err)?;
        match key {
            Key::Escape | Key::CtrlC | Key::Char('\u{4}') => return Ok(()),
            Key::Enter if len > 0 => {
                let row = visible[index];
                println!(
                    "  {}  ·  {}",
                    clean(field(row, "name")),
                    clean(field(row, "account"))
                );
                println!("{}", ssh_command(row)?);
                return Ok(());
            }
            Key::ArrowDown | Key::Tab if len > 0 => index = (index + 1) % len,
            Key::ArrowUp | Key::BackTab if len > 0 => index = (index + len - 1) % len,
            Key::Backspace => {
                query.pop();
                index = 0;
            }
            Key::Char(c) if !c.is_control() && query.len() < 256 => {
                query.push(c);
                index = 0;
            }
            _ => {}
        }
    }
}
