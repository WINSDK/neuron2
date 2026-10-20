//! `neuron2`: onboard configuration for Razer devices from the command line.
//!
//! Layout: [`cli`] is the word grammar (no flags, no dashes), [`help`] the command vocabulary the
//! parser checks and `help` renders, [`cmd`] one module per command group, [`out`] the output
//! contract (every result is a sequence of tables), [`table`] the box-drawing renderer, [`pager`]
//! the scrolling viewer for output taller than the terminal, [`tips`]
//! the error "tip:" handler, [`spec`] the text specs and catalogue. Reads are `n2_device::read`;
//! device selection is `n2_device::Registry::resolve`.

mod cli;
mod cmd;
#[cfg(test)]
mod e2e;
mod help;
mod out;
mod pager;
mod spec;
mod table;
#[cfg(test)]
mod testing;
mod tips;

use n2_device::Registry;
use std::io::Write as _;
use std::process::ExitCode;

/// Load the registry and run one parsed command line. Everything a command wants to say is in the
/// `Out`.
fn execute(parsed: cli::Parsed) -> anyhow::Result<out::Out> {
    let (reg, warnings) = Registry::load_with_warnings()?;
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    cmd::run_parsed(parsed, &reg)
}

fn print(o: &out::Out, all: bool) {
    // std writes UTF-8 to a Windows console as UTF-16, so the box glyphs need no code page.
    let style = table::detect_style();
    let text = o.render(style, table::detect_width());
    // Taller than the terminal, on a terminal, without `all`: scroll it in the pager instead.
    // The pager re-fits the tables to the width the terminal has when it is resized.
    if pager::page_if_needed(all, &text, &|cols| o.render(style, Some(cols))) {
        return;
    }
    let _ = writeln!(std::io::stdout(), "{text}");
}

fn main() -> ExitCode {
    let mut words = Vec::new();
    for a in std::env::args_os().skip(1) {
        if let Ok(w) = a.into_string() {
            words.push(w);
        } else {
            eprintln!("{}", out::error_text("a word is not valid text", None));
            return ExitCode::from(2);
        }
    }
    let parsed = match cli::parse(&words) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}", out::error_text(&e.message, e.tip.as_deref()));
            return ExitCode::from(2);
        }
    };
    // `neuron2 help` and `<group> help` need no registry and no device.
    if matches!(parsed.action, cli::Action::Help(_)) {
        let group = match parsed.action {
            cli::Action::Help(g) => g,
            cli::Action::Run(_) => None,
        };
        print(&help::help_for(group), parsed.globals.all);
        return ExitCode::SUCCESS;
    }
    let all = parsed.globals.all;
    // A roomy stack: the command tree is built and walked on this thread.
    let worker = std::thread::Builder::new()
        .name("neuron2".into())
        .stack_size(16 << 20)
        .spawn(move || execute(parsed));
    let result = match worker {
        Ok(h) => h
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the command panicked"))),
        Err(e) => Err(anyhow::anyhow!("could not start the command thread: {e}")),
    };
    match result {
        Ok(o) => {
            print(&o, all);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", tips::render_error(&e));
            ExitCode::FAILURE
        }
    }
}
