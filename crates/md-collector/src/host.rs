//! The collector's own memory and CPU, and the host's (ADR-047), with the
//! host's stall time and OOM kills (ADR-049): read from `/proc` and the
//! collector's cgroup v2 every slow period and pushed with the other
//! metrics. No node_exporter. A read that fails omits its samples (as
//! `lake_disk_free_bytes` before the first free-space reading); it never
//! stops collection.

use obs_push::Sample;

use crate::obs::sample;

/// Where cgroup v2 is mounted.
pub const CGROUP_ROOT: &str = "/sys/fs/cgroup";

/// The files read, injected so that tests give fixed text (no real host
/// read in tests).
pub trait ProcFiles: Send + Sync {
    /// The text of a file under `/proc` or `/sys/fs/cgroup`; `None` when it
    /// cannot be read.
    fn read(&self, path: &str) -> Option<String>;
    /// USER_HZ, the unit of the times in `/proc/self/stat` and `/proc/stat`.
    fn ticks_per_s(&self) -> u64;
}

/// The real files; USER_HZ from `sysconf(_SC_CLK_TCK)`.
pub struct RealProc;

impl ProcFiles for RealProc {
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn ticks_per_s(&self) -> u64 {
        rustix::param::clock_ticks_per_second()
    }
}

/// The cgroup v2 path of `/proc/self/cgroup` (the `0::` line).
pub fn cgroup_path(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|l| l.strip_prefix("0::"))
        .map(str::trim)
        .filter(|p| p.starts_with('/'))
}

/// A cgroup memory file in bytes; `None` for `max` (no limit) or text that
/// is not a number.
pub fn cgroup_bytes(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// utime + stime of `/proc/<pid>/stat` (fields 14 and 15), in ticks. The
/// command name (field 2) may hold spaces and `)`, so the fields are counted
/// from the last `)`: field 3 is the first after it.
pub fn process_ticks(stat: &str) -> Option<u64> {
    let (_, rest) = stat.rsplit_once(')')?;
    let f: Vec<&str> = rest.split_whitespace().collect();
    let utime: u64 = f.get(14 - 3)?.parse().ok()?;
    let stime: u64 = f.get(15 - 3)?.parse().ok()?;
    utime.checked_add(stime)
}

/// The fields of `/proc/meminfo` read here, in bytes; a missing field is
/// `None`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MemInfo {
    pub total: Option<u64>,
    pub available: Option<u64>,
    pub swap_total: Option<u64>,
    pub swap_free: Option<u64>,
}

/// `Name:  <n> kB` lines; the kernel's "kB" is KiB (proc(5)).
pub fn meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let slot = match name.trim() {
            "MemTotal" => &mut m.total,
            "MemAvailable" => &mut m.available,
            "SwapTotal" => &mut m.swap_total,
            "SwapFree" => &mut m.swap_free,
            _ => continue,
        };
        let mut it = rest.split_whitespace();
        let (Some(n), Some("kB")) = (it.next(), it.next()) else {
            continue;
        };
        *slot = n.parse::<u64>().ok().and_then(|k| k.checked_mul(1024));
    }
    m
}

/// The 1-minute load average of `/proc/loadavg`.
pub fn load1(text: &str) -> Option<f64> {
    let v: f64 = text.split_whitespace().next()?.parse().ok()?;
    v.is_finite().then_some(v)
}

/// (mode, field after `cpu`) of the modes pushed; nice, irq, softirq and
/// steal are not (ADR-047).
const MODES: [(&str, usize); 4] = [("user", 0), ("system", 2), ("idle", 3), ("iowait", 4)];

/// The modes of the first line of `/proc/stat` pushed as
/// `host_cpu_seconds_total`, in ticks. A mode missing from the line is left
/// out.
pub fn cpu_modes(text: &str) -> Vec<(&'static str, u64)> {
    let Some(rest) = text.lines().next().and_then(|l| l.strip_prefix("cpu ")) else {
        return Vec::new();
    };
    let f: Vec<&str> = rest.split_whitespace().collect();
    MODES
        .iter()
        .filter_map(|(m, i)| Some((*m, f.get(*i)?.parse().ok()?)))
        .collect()
}

/// The `total=` of the `some` and `full` lines of `/proc/pressure/<resource>`
/// (PSI), in microseconds since boot. A line that is missing or has no
/// readable total is left out.
pub fn pressure(text: &str) -> Vec<(&'static str, u64)> {
    ["some", "full"]
        .into_iter()
        .filter_map(|kind| {
            let total = text.lines().find_map(|l| {
                let mut f = l.split_whitespace();
                (f.next()? == kind)
                    .then(|| f.find_map(|x| x.strip_prefix("total=")))
                    .flatten()
            })?;
            Some((kind, total.parse().ok()?))
        })
        .collect()
}

/// `oom_kill` of `/proc/vmstat`: every process the kernel's OOM killer ended
/// since boot, also at a unit's own `MemoryMax`.
pub fn oom_kills(text: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        (f.next()? == "oom_kill").then(|| f.next()?.parse().ok())?
    })
}

/// Every sample of one slow period: the collector's with label `venue`, the
/// host's with label `host` (one series per host, as `node_clock_offset_ms`).
pub fn samples(files: &dyn ProcFiles, venue: &str, host: &str, ts_ms: i64) -> Vec<Sample> {
    let v = [("venue", venue)];
    let h = [("host", host)];
    let mut out = Vec::new();
    // Ticks to seconds; USER_HZ 0 (unknown) pushes no CPU seconds.
    let hz = files.ticks_per_s();
    let secs = |ticks: u64| (hz > 0).then(|| ticks as f64 / hz as f64);
    if let Some(dir) = files
        .read("/proc/self/cgroup")
        .as_deref()
        .and_then(cgroup_path)
        .map(|p| format!("{CGROUP_ROOT}{p}"))
    {
        for (file, name) in [
            ("memory.current", "md_collector_memory_bytes"),
            ("memory.max", "md_collector_memory_max_bytes"),
            ("memory.peak", "md_collector_memory_peak_bytes"),
        ] {
            if let Some(b) = files
                .read(&format!("{dir}/{file}"))
                .as_deref()
                .and_then(cgroup_bytes)
            {
                out.push(sample(name, &v, b as f64, ts_ms));
            }
        }
    }
    if let Some(s) = files
        .read("/proc/self/stat")
        .as_deref()
        .and_then(process_ticks)
        .and_then(secs)
    {
        out.push(sample("md_collector_cpu_seconds_total", &v, s, ts_ms));
    }
    if let Some(text) = files.read("/proc/meminfo") {
        let m = meminfo(&text);
        for (name, b) in [
            ("host_memory_total_bytes", m.total),
            ("host_memory_available_bytes", m.available),
            ("host_swap_total_bytes", m.swap_total),
            ("host_swap_free_bytes", m.swap_free),
        ] {
            if let Some(b) = b {
                out.push(sample(name, &h, b as f64, ts_ms));
            }
        }
    }
    if let Some(l) = files.read("/proc/loadavg").as_deref().and_then(load1) {
        out.push(sample("host_load1", &h, l, ts_ms));
    }
    if let Some(text) = files.read("/proc/stat") {
        for (mode, ticks) in cpu_modes(&text) {
            if let Some(s) = secs(ticks) {
                out.push(sample(
                    "host_cpu_seconds_total",
                    &[("host", host), ("mode", mode)],
                    s,
                    ts_ms,
                ));
            }
        }
    }
    for resource in ["cpu", "memory", "io"] {
        let Some(text) = files.read(&format!("/proc/pressure/{resource}")) else {
            continue;
        };
        for (kind, us) in pressure(&text) {
            out.push(sample(
                "host_pressure_stall_seconds_total",
                &[("host", host), ("resource", resource), ("kind", kind)],
                us as f64 / 1e6,
                ts_ms,
            ));
        }
    }
    if let Some(n) = files.read("/proc/vmstat").as_deref().and_then(oom_kills) {
        out.push(sample("host_oom_kills_total", &h, n as f64, ts_ms));
    }
    out
}
