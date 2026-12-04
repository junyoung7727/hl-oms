//! `daily-job-alert --alertmanager 127.0.0.1:<port> --vm 127.0.0.1:<port>
//! fire|resolve <unit>`: the `OnFailure=`/`OnSuccess=` handler of the daily
//! jobs (ADR-043, ADR-045). Exit code 2: a refused command line, unit or
//! address (nothing posted); 1: Alertmanager did not take the alert, or
//! VictoriaMetrics did not take the job metrics, within the retries.

use std::process::Command;
use std::time::SystemTime;

use daily_job_alert::{Failure, Retry, run};

const SYSTEMCTL: &str = "/usr/bin/systemctl";

/// The unit properties `run` reads.
const PROPERTIES: &[&str] = &[
    "Result",
    "ExecMainStatus",
    "ExecMainStartTimestampMonotonic",
    "ExecMainExitTimestampMonotonic",
    "MemoryPeak",
    "MemoryMax",
    "CPUUsageNSec",
];

/// `systemctl show` of the unit with `PROPERTIES`; `None` when systemctl
/// fails.
fn show(unit: &str) -> Option<String> {
    let mut c = Command::new(SYSTEMCTL);
    c.arg("show");
    for p in PROPERTIES {
        c.args(["-p", p]);
    }
    let out = c.args(["--", unit]).output().ok()?;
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
        Ok(()) => eprintln!(
            "daily-job-alert: posted {} for {} and pushed its metrics",
            args[4], args[5]
        ),
        Err(Failure::Refused(e)) => {
            eprintln!("daily-job-alert: refused: {e}");
            std::process::exit(2);
        }
        Err(Failure::NotPosted(e)) => {
            eprintln!("daily-job-alert: {e}");
            std::process::exit(1);
        }
        Err(Failure::NotPushed(e)) => {
            eprintln!(
                "daily-job-alert: posted {} for {}, but {e}",
                args[4], args[5]
            );
            std::process::exit(1);
        }
    }
}
