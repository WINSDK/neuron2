//! `neuron2`: onboard configuration for Razer devices from the command line.
//!
//! Layout: [`cli`] is the grammar, [`cmd`] has one module per command group, [`out`] the output
//! contract (every result is a sequence of tables), [`table`] the box-drawing renderer, [`tips`] the error "tip:" handler, [`spec`] the text specs and
//! catalogue. Reads are `n2_device::read`; device selection is `n2_device::Registry::resolve`.

mod cli;
mod cmd;
#[cfg(test)]
mod e2e;
mod out;
mod spec;
mod table;
#[cfg(test)]
mod testing;
mod tips;

use clap::Parser as _;
use n2_device::Registry;
use std::io::Write as _;
use std::process::ExitCode;

/// Parse, load the registry, run one command. Everything a command wants to say is in the `Out`.
fn execute(cli: cli::Cli) -> anyhow::Result<out::Out> {
    n2_device::set_writes_paused(cli.safe);
    let (reg, warnings) = Registry::load_with_warnings()?;
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    cmd::dispatch(
        cli.cmd,
        &cmd::Ctx {
            reg: &reg,
            pid: cli.pid,
        },
    )
}

fn main() -> ExitCode {
    let cli = match cli::Cli::try_parse() {
        Ok(c) => c,
        Err(e) if !e.use_stderr() => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{}", tips::format_usage_error(&e));
            return ExitCode::from(2);
        }
    };
    // A roomy stack: the command tree is built and walked on this thread.
    let worker = std::thread::Builder::new()
        .name("neuron2".into())
        .stack_size(16 << 20)
        .spawn(move || execute(cli));
    let result = match worker {
        Ok(h) => h
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the command panicked"))),
        Err(e) => Err(anyhow::anyhow!("could not start the command thread: {e}")),
    };
    match result {
        Ok(o) => {
            // std writes UTF-8 to a Windows console as UTF-16, so the box glyphs need no code page.
            let text = o.render(table::detect_style(), table::detect_width());
            let _ = writeln!(std::io::stdout(), "{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", tips::render_error(&e));
            ExitCode::FAILURE
        }
    }
}
