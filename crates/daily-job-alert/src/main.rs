//! `daily-job-alert --alertmanager 127.0.0.1:<port> fire|resolve <unit>`:
//! the `OnFailure=`/`OnSuccess=` handler of the daily jobs (ADR-043). Exit
//! code 2: a refused command line, unit or address (nothing posted); 1:
//! Alertmanager did not take the alert within the retries.

use std::process::Command;
use std::time::SystemTime;

use daily_job_alert::{Failure, Retry, run};

const SYSTEMCTL: &str = "/usr/bin/systemctl";

/// `Result=` and `ExecMainStatus=` of the unit; `None` when systemctl fails.
fn show(unit: &str) -> Option<String> {
    let out = Command::new(SYSTEMCTL)
        .args(["show", "-p", "Result", "-p", "ExecMainStatus", "--", unit])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn main() {
    let args: Option<Vec<String>> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string().ok())
        .collect();
    let Some(args) = args else {
        eprintln!("daily-job-alert: an argument is not UTF-8");
        std::process::exit(2);
    };
    match run(&args, show, SystemTime::now(), &Retry::DEFAULT) {
        Ok(()) => eprintln!("daily-job-alert: posted {} for {}", args[2], args[3]),
        Err(Failure::Refused(e)) => {
            eprintln!("daily-job-alert: refused: {e}");
            std::process::exit(2);
        }
        Err(Failure::NotPosted(e)) => {
            eprintln!("daily-job-alert: {e}");
            std::process::exit(1);
        }
    }
}
