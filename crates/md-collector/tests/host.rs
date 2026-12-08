//! The collector's own and the host's memory and CPU (ADR-047): the
//! parsers on fixed text, and the samples of one period with injected
//! files (no real host read).

use std::collections::BTreeMap;

use md_collector::host::{
    MemInfo, ProcFiles, cgroup_bytes, cgroup_path, cpu_modes, load1, meminfo, oom_kills, pressure,
    process_ticks, samples,
};
use obs_push::Sample;

const CGROUP: &str = "0::/trading.slice/md-collector@bybit.service\n";
const UNIT: &str = "/sys/fs/cgroup/trading.slice/md-collector@bybit.service";
/// A command name with a space and a `)`: the fields start after the last `)`.
const STAT: &str = "4242 (md coll) x) S 1 4242 4242 0 -1 4194560 2405 0 0 0 731 245 3 4 20 0 9 0 3456 123456789 4567 18446744073709551615\n";
const MEMINFO: &str = "MemTotal:       31825444 kB\nMemFree:         1234567 kB\nMemAvailable:   21443388 kB\nBuffers:          123456 kB\nSwapCached:       100000 kB\nSwapTotal:       8388604 kB\nSwapFree:         644488 kB\n";
const LOADAVG: &str = "2.84 1.92 1.96 1/4357 1984407\n";
const PROC_STAT: &str = "cpu  1304614074 14713085 177351243 3203206132 12101184 0 189838 0 1332082 0\ncpu0 1 2 3 4 5 6 7 8 9 10\nintr 1 2 3\n";
const PRESSURE_CPU: &str = "some avg10=40.35 avg60=15.73 avg300=9.87 total=181744785922\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n";
const PRESSURE_MEMORY: &str = "some avg10=0.00 avg60=0.00 avg300=0.00 total=6639326707\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=6442128028\n";
const PRESSURE_IO: &str = "some avg10=0.00 avg60=0.16 avg300=0.36 total=22371430855\nfull avg10=0.00 avg60=0.15 avg300=0.30 total=16790761202\n";
const VMSTAT: &str = "nr_free_pages 123456\npgmajfault 987\noom_kill 43\nnuma_hit 5\n";

#[test]
fn cgroup_v2_path_is_the_0_line() {
    assert_eq!(
        cgroup_path(CGROUP),
        Some("/trading.slice/md-collector@bybit.service")
    );
    // A hybrid host lists v1 controllers first.
    assert_eq!(
        cgroup_path("12:cpuset:/\n1:name=systemd:/x\n0::/system.slice/a.service\n"),
        Some("/system.slice/a.service")
    );
    // A `0::` line without an absolute path names no directory.
    assert_eq!(cgroup_path("0::\n"), None);
    assert_eq!(cgroup_path("0::system.slice/a.service\n"), None);
    // cgroup v1 only: no `0::` line.
    assert_eq!(cgroup_path("1:name=systemd:/x\n"), None);
    assert_eq!(cgroup_path(""), None);
}

#[test]
fn cgroup_bytes_omit_max() {
    assert_eq!(cgroup_bytes("79892480\n"), Some(79_892_480));
    assert_eq!(cgroup_bytes("max\n"), None);
    assert_eq!(cgroup_bytes(""), None);
    assert_eq!(cgroup_bytes("12 kB"), None);
}

#[test]
fn process_ticks_are_utime_plus_stime() {
    assert_eq!(process_ticks(STAT), Some(731 + 245));
    // Cut before stime.
    assert_eq!(
        process_ticks("4242 (a) S 1 4242 4242 0 -1 4194560 2405 0 0 0 731"),
        None
    );
    assert_eq!(process_ticks("no parenthesis 1 2 3"), None);
    assert_eq!(process_ticks(""), None);
}

#[test]
fn meminfo_fields_in_bytes_and_a_missing_one() {
    assert_eq!(
        meminfo(MEMINFO),
        MemInfo {
            total: Some(31_825_444 * 1024),
            available: Some(21_443_388 * 1024),
            swap_total: Some(8_388_604 * 1024),
            swap_free: Some(644_488 * 1024),
        }
    );
    // No MemAvailable (kernels before 3.14) and no swap lines: those are
    // `None`, not 0. `SwapCached` is not `SwapTotal`.
    let m = meminfo("MemTotal:       1000 kB\nSwapCached:  7 kB\nSwapFree: x kB\n");
    assert_eq!(
        m,
        MemInfo {
            total: Some(1000 * 1024),
            ..MemInfo::default()
        }
    );
    assert_eq!(meminfo(""), MemInfo::default());
    // A value without its `kB` unit is not read as bytes or KiB.
    assert_eq!(meminfo("MemTotal:       1000\n"), MemInfo::default());
}

#[test]
fn load1_is_the_first_field() {
    assert_eq!(load1(LOADAVG), Some(2.84));
    assert_eq!(load1(""), None);
    assert_eq!(load1("x 1 2"), None);
}

#[test]
fn cpu_modes_of_the_first_line_and_a_missing_one() {
    assert_eq!(
        cpu_modes(PROC_STAT),
        vec![
            ("user", 1_304_614_074),
            ("system", 177_351_243),
            ("idle", 3_203_206_132),
            ("iowait", 12_101_184),
        ]
    );
    // A line of four fields (no iowait): the modes that are there.
    assert_eq!(
        cpu_modes("cpu  10 1 20 30\n"),
        vec![("user", 10), ("system", 20), ("idle", 30)]
    );
    // Not the aggregate line first, or nothing.
    assert_eq!(cpu_modes("cpu0 1 2 3 4 5\n"), Vec::new());
    assert_eq!(cpu_modes(""), Vec::new());
}

#[test]
fn pressure_totals_of_some_and_full() {
    assert_eq!(
        pressure(PRESSURE_IO),
        vec![("some", 22_371_430_855), ("full", 16_790_761_202)]
    );
    // No `full` line (the CPU file before kernel 5.13): `some` only.
    assert_eq!(
        pressure("some avg10=0.00 avg60=0.00 avg300=0.00 total=77\n"),
        vec![("some", 77)]
    );
    // A line without a readable total is left out, the other stays.
    assert_eq!(
        pressure("some avg10=0.00 total=x\nfull avg10=0.00 total=9\n"),
        vec![("full", 9)]
    );
    assert_eq!(pressure("some avg10=0.00\nfull total=-1\n"), Vec::new());
    // Other words, garbage, nothing. `total` only as its own field.
    assert_eq!(pressure("somewhat total=1\nsome subtotal=2\n"), Vec::new());
    assert_eq!(pressure("\u{0}garbage=\n\n="), Vec::new());
    assert_eq!(pressure(""), Vec::new());
}

#[test]
fn oom_kills_is_the_oom_kill_line() {
    assert_eq!(oom_kills(VMSTAT), Some(43));
    // Another counter whose name starts the same, or no number.
    assert_eq!(oom_kills("oom_kill_x 7\n"), None);
    assert_eq!(oom_kills("oom_kill\n"), None);
    assert_eq!(oom_kills("oom_kill x\n"), None);
    // Before kernel 4.13, or nothing.
    assert_eq!(oom_kills("nr_free_pages 1\n"), None);
    assert_eq!(oom_kills(""), None);
}

struct Files {
    map: BTreeMap<String, String>,
    hz: u64,
}

impl Files {
    fn full() -> Files {
        let mut map = BTreeMap::new();
        for (p, t) in [
            ("/proc/self/cgroup", CGROUP),
            ("/proc/self/stat", STAT),
            ("/proc/meminfo", MEMINFO),
            ("/proc/loadavg", LOADAVG),
            ("/proc/stat", PROC_STAT),
            ("/proc/pressure/cpu", PRESSURE_CPU),
            ("/proc/pressure/memory", PRESSURE_MEMORY),
            ("/proc/pressure/io", PRESSURE_IO),
            ("/proc/vmstat", VMSTAT),
        ] {
            map.insert(p.to_string(), t.to_string());
        }
        map.insert(format!("{UNIT}/memory.current"), "79892480\n".into());
        map.insert(format!("{UNIT}/memory.max"), "1073741824\n".into());
        map.insert(format!("{UNIT}/memory.peak"), "190922752\n".into());
        Files { map, hz: 100 }
    }
    fn without(mut self, path: &str) -> Files {
        assert!(self.map.remove(path).is_some(), "{path}");
        self
    }
    fn with(mut self, path: &str, text: &str) -> Files {
        self.map.insert(path.to_string(), text.to_string());
        self
    }
}

impl ProcFiles for Files {
    fn read(&self, path: &str) -> Option<String> {
        self.map.get(path).cloned()
    }
    fn ticks_per_s(&self) -> u64 {
        self.hz
    }
}

/// (name, labels without `__name__`) → value.
fn by_series(s: &[Sample]) -> BTreeMap<(String, BTreeMap<String, String>), f64> {
    let mut out = BTreeMap::new();
    for x in s {
        assert_eq!(x.ts_ms, 1_700_000_000_000);
        let key = (x.name.clone(), x.labels.clone());
        assert!(
            out.insert(key, x.value).is_none(),
            "one sample per series: {}",
            x.name
        );
    }
    out
}

fn get(
    m: &BTreeMap<(String, BTreeMap<String, String>), f64>,
    name: &str,
    l: &[(&str, &str)],
) -> Option<f64> {
    let labels = l
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    m.get(&(name.to_string(), labels)).copied()
}

const V: [(&str, &str); 1] = [("venue", "bybit")];
const H: [(&str, &str); 1] = [("host", "pc")];

#[test]
fn one_period_pushes_the_collector_and_the_host() {
    let m = by_series(&samples(&Files::full(), "bybit", "pc", 1_700_000_000_000));
    assert_eq!(get(&m, "md_collector_memory_bytes", &V), Some(79_892_480.0));
    assert_eq!(
        get(&m, "md_collector_memory_max_bytes", &V),
        Some(1_073_741_824.0)
    );
    assert_eq!(
        get(&m, "md_collector_memory_peak_bytes", &V),
        Some(190_922_752.0)
    );
    assert_eq!(get(&m, "md_collector_cpu_seconds_total", &V), Some(9.76));
    assert_eq!(
        get(&m, "host_memory_total_bytes", &H),
        Some(31_825_444.0 * 1024.0)
    );
    assert_eq!(
        get(&m, "host_memory_available_bytes", &H),
        Some(21_443_388.0 * 1024.0)
    );
    assert_eq!(
        get(&m, "host_swap_total_bytes", &H),
        Some(8_388_604.0 * 1024.0)
    );
    assert_eq!(
        get(&m, "host_swap_free_bytes", &H),
        Some(644_488.0 * 1024.0)
    );
    assert_eq!(get(&m, "host_load1", &H), Some(2.84));
    for (mode, ticks) in [
        ("user", 1_304_614_074.0),
        ("system", 177_351_243.0),
        ("idle", 3_203_206_132.0),
        ("iowait", 12_101_184.0),
    ] {
        assert_eq!(
            get(
                &m,
                "host_cpu_seconds_total",
                &[("host", "pc"), ("mode", mode)]
            ),
            Some(ticks / 100.0),
            "{mode}"
        );
    }
    for (resource, kind, want) in [
        ("cpu", "some", 181_744.785922),
        ("cpu", "full", 0.0),
        ("memory", "some", 6_639.326707),
        ("memory", "full", 6_442.128028),
        ("io", "some", 22_371.430855),
        ("io", "full", 16_790.761202),
    ] {
        let l = [("host", "pc"), ("resource", resource), ("kind", kind)];
        assert_eq!(
            get(&m, "host_pressure_stall_seconds_total", &l),
            Some(want),
            "{resource} {kind}"
        );
    }
    assert_eq!(get(&m, "host_oom_kills_total", &H), Some(43.0));
    assert_eq!(m.len(), 4 + 5 + 4 + 6 + 1);
}

#[test]
fn a_failed_read_omits_only_its_samples() {
    let names = |f: &Files| -> Vec<String> {
        let mut v: Vec<String> = samples(f, "bybit", "pc", 1_700_000_000_000)
            .into_iter()
            .map(|s| s.name)
            .collect();
        v.dedup();
        v
    };
    let all = names(&Files::full());
    let minus = |gone: &[&str]| -> Vec<String> {
        all.iter()
            .filter(|n| !gone.contains(&n.as_str()))
            .cloned()
            .collect()
    };
    // No limit (`max`) and a kernel without memory.peak (before 5.19).
    let f = Files::full()
        .with(&format!("{UNIT}/memory.max"), "max\n")
        .without(&format!("{UNIT}/memory.peak"));
    assert_eq!(
        names(&f),
        minus(&[
            "md_collector_memory_max_bytes",
            "md_collector_memory_peak_bytes"
        ])
    );
    // No cgroup v2 path: none of the cgroup figures, the rest stays.
    let f = Files::full().with("/proc/self/cgroup", "1:name=systemd:/x\n");
    assert_eq!(
        names(&f),
        minus(&[
            "md_collector_memory_bytes",
            "md_collector_memory_max_bytes",
            "md_collector_memory_peak_bytes"
        ])
    );
    let f = Files::full().without("/proc/self/stat");
    assert_eq!(names(&f), minus(&["md_collector_cpu_seconds_total"]));
    let f = Files::full().without("/proc/meminfo");
    assert_eq!(
        names(&f),
        minus(&[
            "host_memory_total_bytes",
            "host_memory_available_bytes",
            "host_swap_total_bytes",
            "host_swap_free_bytes"
        ])
    );
    let f = Files::full().without("/proc/loadavg");
    assert_eq!(names(&f), minus(&["host_load1"]));
    let f = Files::full().without("/proc/stat");
    assert_eq!(names(&f), minus(&["host_cpu_seconds_total"]));
    let f = Files::full().without("/proc/vmstat");
    assert_eq!(names(&f), minus(&["host_oom_kills_total"]));
    // One pressure file missing, one without its `full` line: only those
    // series. A kernel without PSI has none of the three files.
    let pressures = |f: &Files| -> Vec<String> {
        samples(f, "bybit", "pc", 1_700_000_000_000)
            .into_iter()
            .filter(|s| s.name == "host_pressure_stall_seconds_total")
            .map(|s| format!("{} {}", s.labels["resource"], s.labels["kind"]))
            .collect()
    };
    let f = Files::full()
        .without("/proc/pressure/memory")
        .with("/proc/pressure/cpu", "some avg10=0.00 total=77\n");
    assert_eq!(pressures(&f), ["cpu some", "io some", "io full"]);
    assert_eq!(names(&f), all);
    let f = Files::full()
        .without("/proc/pressure/cpu")
        .without("/proc/pressure/memory")
        .without("/proc/pressure/io");
    assert_eq!(names(&f), minus(&["host_pressure_stall_seconds_total"]));
    // USER_HZ unknown: no CPU seconds at all, rather than a wrong unit.
    let mut f = Files::full();
    f.hz = 0;
    assert_eq!(
        names(&f),
        minus(&["md_collector_cpu_seconds_total", "host_cpu_seconds_total"])
    );
    // Nothing readable: nothing pushed, no panic.
    let f = Files {
        map: BTreeMap::new(),
        hz: 100,
    };
    assert!(samples(&f, "bybit", "pc", 1_700_000_000_000).is_empty());
}
