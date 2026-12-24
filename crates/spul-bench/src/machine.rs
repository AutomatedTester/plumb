//! What a result says about the machine it was measured on.

use std::process::Command;

use spul_protocol::performance::{Arch, Machine};

/// This machine. `runner` is whose it is: GitHub's in its hosted jobs, one's
/// own in its self-hosted ones, and `local` anywhere else.
pub fn here() -> Result<Machine, String> {
    let runner = match std::env::var("RUNNER_ENVIRONMENT") {
        Ok(kind) if kind == "github-hosted" || kind == "self-hosted" => kind,
        _ => "local".to_owned(),
    };
    let cores = std::thread::available_parallelism()
        .map_err(|e| format!("cannot count the processors: {e}"))?;
    let (processor, memory_bytes, os) = if cfg!(target_os = "macos") {
        let sysctl = |name| said("sysctl", &["-n", name]);
        (
            sysctl("machdep.cpu.brand_string")?,
            sysctl("hw.memsize")?
                .parse()
                .map_err(|e| format!("cannot read hw.memsize: {e}"))?,
            format!("macOS {}", said("sw_vers", &["-productVersion"])?),
        )
    } else {
        linux(
            &read("/proc/cpuinfo")?,
            &read("/proc/meminfo")?,
            &read("/etc/os-release")?,
        )?
    };
    Ok(Machine {
        runner,
        processor,
        cores: cores.get() as u32,
        memory_bytes,
        os,
        arch: match std::env::consts::ARCH {
            "x86_64" => Arch::X86_64,
            "aarch64" => Arch::Aarch64,
            other => return Err(format!("no name for the architecture {other}")),
        },
    })
}

fn read(path: &str) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {path}: {e}"))
}

fn said(command: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(command)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {command}: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// The processor, the memory in bytes and the system, from Linux's own files.
fn linux(cpuinfo: &str, meminfo: &str, release: &str) -> Result<(String, u64, String), String> {
    let field = |text: &str, name: &str, separator: char| {
        text.lines()
            .filter_map(|line| line.split_once(separator))
            .find(|(key, _)| key.trim() == name)
            .map(|(_, value)| value.trim().trim_matches('"').to_owned())
    };
    // An Arm processor gives no model name, only numbers for one.
    let processor = field(cpuinfo, "model name", ':').unwrap_or_else(|| "unnamed".to_owned());
    let memory = field(meminfo, "MemTotal", ':')
        .and_then(|kb| kb.trim_end_matches(" kB").parse::<u64>().ok())
        .ok_or("/proc/meminfo has no MemTotal")?;
    let os = field(release, "PRETTY_NAME", '=').ok_or("/etc/os-release has no PRETTY_NAME")?;
    Ok((processor, memory * 1024, os))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_names_its_processor_memory_and_system() {
        let (processor, memory, os) = linux(
            "processor\t: 0\nmodel name\t: AMD EPYC 7763 64-Core Processor\n",
            "MemTotal:       16379472 kB\nMemFree:  1 kB\n",
            "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.3 LTS\"\n",
        )
        .unwrap();
        assert_eq!(processor, "AMD EPYC 7763 64-Core Processor");
        assert_eq!(memory, 16_379_472 * 1024);
        assert_eq!(os, "Ubuntu 24.04.3 LTS");
    }

    #[test]
    fn this_machine_can_be_described() {
        let machine = here().unwrap();
        assert!(machine.cores >= 1 && machine.memory_bytes > 1 << 20);
        assert!(!machine.processor.is_empty() && !machine.os.is_empty());
    }
}
