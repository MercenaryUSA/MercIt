//! Lightweight performance instrumentation. Records named timestamps relative to
//! the start of an operation. Never records image content.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;

#[derive(Clone, Debug)]
pub struct Timeline {
    pub start: Instant,
    pub marks: Vec<(&'static str, Duration)>,
}

impl Timeline {
    pub fn new() -> Self {
        Self::starting_at(Instant::now())
    }
    pub fn starting_at(start: Instant) -> Self {
        Self {
            start,
            marks: Vec::new(),
        }
    }
    pub fn mark(&mut self, name: &'static str) {
        self.marks.push((name, self.start.elapsed()));
    }
    pub fn has(&self, name: &str) -> bool {
        self.marks.iter().any(|(n, _)| *n == name)
    }
    pub fn summary(&self) -> String {
        self.marks
            .iter()
            .map(|(n, d)| format!("{n} {:.1}ms", d.as_secs_f64() * 1000.0))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl Default for Timeline {
    fn default() -> Self {
        Self::new()
    }
}

pub struct MemoryInfo {
    pub private_bytes: usize,
    pub working_set: usize,
}

pub fn memory() -> MemoryInfo {
    unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let _ = GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
            c.cb,
        );
        MemoryInfo {
            private_bytes: c.PrivateUsage,
            working_set: c.WorkingSetSize,
        }
    }
}

impl MemoryInfo {
    pub fn summary(&self) -> String {
        format!(
            "private {:.1} MB, working set {:.1} MB",
            self.private_bytes as f64 / 1048576.0,
            self.working_set as f64 / 1048576.0
        )
    }
}

pub struct Diagnostics {
    pub enabled: bool,
    pub path: PathBuf,
    pub last_capture: String,
    pub last_export: String,
}

impl Diagnostics {
    pub fn log(&mut self, line: &str) {
        super::util::debug_log(line);
        if !self.enabled {
            return;
        }
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(f, "{line}");
        }
    }
}
