//! What the terminals opened on a machine use there (row O-C07). Each has
//! its id in the environment of all it started, which the user's own
//! processes can be asked for.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What one terminal's programs use, in the words of `director-terminal`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Bytes in memory.
    pub memory: u64,
    /// Percent of the whole machine: 100 is every core busy.
    pub cpu: f32,
    pub processes: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Computer {
    pub memory_total: u64,
    pub memory_used: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Load {
    pub terminals: BTreeMap<String, Usage>,
    pub computer: Computer,
}

/// Prints `machine TICKS PAGE CORES TOTAL_KB AVAILABLE_KB`, then twice
/// `at UPTIME` and `t ID PID PAGES TICKS` for each process of a terminal.
/// macOS has no `/proc`; there `ps` says it at once, as
/// `p ID PID KB PERCENT`.
pub const LOOK: &str = r#"
if [ -r /proc/uptime ]; then
  cores=$(getconf _NPROCESSORS_ONLN 2>/dev/null || grep -c ^processor /proc/cpuinfo)
  mem=$(awk '/^MemTotal:/{t=$2} /^MemAvailable:/{a=$2} END{print t, a}' /proc/meminfo)
  echo "machine $(getconf CLK_TCK 2>/dev/null || echo 100) $(getconf PAGESIZE 2>/dev/null || echo 4096) $cores $mem"
  look() {
    read -r up _ </proc/uptime
    echo "at $up"
    for f in $(grep -l 'DIRECTOR_TERMINAL=' /proc/[0-9]*/environ 2>/dev/null); do
      d=${f%/environ}
      id=$( { tr '\0' '\n' <"$f"; } 2>/dev/null | sed -n 's/^DIRECTOR_TERMINAL=//p' | head -n 1)
      { read -r stat <"$d/stat"; } 2>/dev/null || continue
      { read -r _ pages _ <"$d/statm"; } 2>/dev/null || continue
      # A program's name is in brackets, and can have any in it.
      set -- ${stat##*) }
      echo "t $id ${d#/proc/} $pages $((${12} + ${13}))"
    done
  }
  look
  sleep 1
  look
else
  free=$(vm_stat | awk '/page size of/{p=$8} /^Pages (free|inactive|speculative)/{n+=$NF} END{printf "%d", n*p/1024}')
  echo "machine 0 1024 $(sysctl -n hw.ncpu) $(($(sysctl -n hw.memsize) / 1024)) $free"
  ps -axwwE -o pid=,rss=,%cpu=,command= |
    sed -n 's/^ *\([0-9]*\) *\([0-9]*\) *\([0-9.]*\) .*DIRECTOR_TERMINAL=\([0-9a-f]\{1,\}\).*/p \4 \1 \2 \3/p'
fi
"#;

/// The same for Windows, where the time a process had is in units of 100 ns.
/// A terminal's shell wrote its number into a file named after the mark; one
/// that is left over names a process that is gone, or began after it.
///
/// A program of Git's own shell is started by a copy of the shell that ends
/// at once, so Windows names a parent that is gone. The shell knows the real
/// one, and says so in `up`.
pub const LOOK_ON_WINDOWS: &str = r#"
up=
for d in /proc/[0-9]*; do
  { read -r w <"$d/winpid" && read -r p <"$d/ppid" && read -r p <"/proc/$p/winpid"; } 2>/dev/null &&
    up="$up $w:$p"
done
UP=$up powershell.exe -NoProfile -NonInteractive -Command '
$o = Get-CimInstance Win32_OperatingSystem
"machine 10000000 1024 $env:NUMBER_OF_PROCESSORS $($o.TotalVisibleMemorySize) $($o.FreePhysicalMemory)"
$marks = @(Get-ChildItem "$env:HOME/.director/terminals" -File -ErrorAction SilentlyContinue)
if (-not $marks) { exit 0 }
$up = @{}
foreach ($x in -split $env:UP) { $w, $p = $x -split ":"; $up[[uint32]$w] = [uint32]$p }
foreach ($n in 1, 2) {
  $all = @(Get-CimInstance Win32_Process)
  "at $((Get-Date).Ticks / 1e7)"
  foreach ($m in $marks) {
    $in = @{}
    $first = [uint32](Get-Content -LiteralPath $m.FullName -TotalCount 1 -ErrorAction SilentlyContinue)
    foreach ($p in $all) {
      if ($p.ProcessId -eq $first -and $p.Name -match "^(ba)?sh\.exe" -and
        $p.CreationDate -le $m.LastWriteTime.AddSeconds(2)) { $in[$first] = 1 }
    }
    do {
      $more = $false
      foreach ($p in $all) {
        if (-not $in[$p.ProcessId] -and ($in[$p.ParentProcessId] -or $in[[uint32]$up[$p.ProcessId]])) { $in[$p.ProcessId] = 1; $more = $true }
      }
    } while ($more)
    foreach ($p in $all) {
      if ($in[$p.ProcessId]) {
        "t $($m.Name) $($p.ProcessId) $([math]::Floor($p.WorkingSetSize / 1024)) $($p.KernelModeTime + $p.UserModeTime)"
      }
    }
  }
  if ($n -eq 1) { Start-Sleep 1 }
}' </dev/null | tr -d '\r'
"#;

/// Reads what [`LOOK`] printed. What cannot be read is left out.
pub fn parse(text: &str) -> Load {
    let mut out = Load::default();
    let (mut ticks, mut page, mut cores) = (0.0f64, 0u64, 1.0f64);
    // When each look was, and the ticks each process had at the first.
    let mut at: Vec<f64> = Vec::new();
    let mut first: BTreeMap<&str, u64> = BTreeMap::new();
    let mut busy: BTreeMap<String, f64> = BTreeMap::new();
    for l in text.lines() {
        let w: Vec<&str> = l.split_whitespace().collect();
        let n = |i: usize| w.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let f = |i: usize| w.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        match w.as_slice() {
            ["machine", ..] => {
                (ticks, page, cores) = (f(1), n(2), f(3).max(1.0));
                out.computer = Computer {
                    memory_total: n(4) * 1024,
                    memory_used: n(4).saturating_sub(n(5)) * 1024,
                };
            }
            ["at", ..] => at.push(f(1)),
            ["t", _, pid, ..] if at.len() < 2 => {
                first.insert(pid, n(4));
            }
            ["t", id, pid, ..] | ["p", id, pid, ..] => {
                let u = out.terminals.entry((*id).to_owned()).or_default();
                u.memory += n(3) * page;
                u.processes += 1;
                *busy.entry((*id).to_owned()).or_default() += if w[0] == "p" {
                    f(4)
                } else {
                    // One that is new had none before.
                    let before = first.get(pid).copied().unwrap_or(0);
                    n(4).saturating_sub(before) as f64
                };
            }
            _ => {}
        }
    }
    let part = match at.as_slice() {
        [a, b, ..] if b > a && ticks > 0.0 => 100.0 / ((b - a) * ticks),
        [_, ..] => 0.0,
        [] => 1.0,
    };
    for (id, u) in &mut out.terminals {
        let b = busy.get(id).copied().unwrap_or(0.0);
        u.cpu = (b * part / cores).clamp(0.0, 100.0) as f32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_looks_say_how_busy_a_terminal_is() {
        let l = parse(
            "motd\nmachine 100 4096 4 8000 6000\nat 10.00\nt aa 7 100 50\nt bb 9 10 5\n\
             at 11.00\nt aa 7 200 150\nt aa 8 100 100\nt bb 9 10 5\n",
        );
        assert_eq!(l.computer.memory_used, 2000 * 1024);
        let aa = l.terminals["aa"];
        assert_eq!((aa.memory, aa.processes), (300 * 4096, 2));
        // Two cores of four.
        assert!((aa.cpu - 50.0).abs() < 0.01, "{aa:?}");
        assert_eq!(l.terminals["bb"].cpu, 0.0);
    }

    #[test]
    fn a_mac_says_it_at_once() {
        let l = parse("machine 0 1024 8 16000 4000\np aa 7 2048 160.0\np aa 8 0 0.0\n");
        let aa = l.terminals["aa"];
        assert_eq!((aa.memory, aa.processes), (2048 * 1024, 2));
        assert!((aa.cpu - 20.0).abs() < 0.01, "{aa:?}");
        assert_eq!(parse(""), Load::default());
    }

    /// The look itself, at a program that is busy.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_busy_program_is_seen_with_its_name_in_brackets() {
        let t = tempfile::tempdir().expect("tmp");
        let odd = t.path().join("a) 1 (b");
        std::os::unix::fs::symlink("/bin/sh", &odd).expect("link");
        let mut busy = std::process::Command::new(&odd)
            .args(["-c", "while :; do :; done"])
            .env("DIRECTOR_TERMINAL", "beef01")
            .spawn()
            .expect("sh");
        let o = std::process::Command::new("/bin/sh")
            .args(["-c", LOOK])
            .output();
        let _ = busy.kill();
        let _ = busy.wait();
        let o = o.expect("look");
        let text = String::from_utf8_lossy(&o.stdout);
        let l = parse(&text);
        let u = l.terminals["beef01"];
        assert!(u.memory > 0 && u.cpu > 0.0 && u.processes == 1, "{text}");
        assert!(l.computer.memory_total > l.computer.memory_used, "{text}");
    }
}
