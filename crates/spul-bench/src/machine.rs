//! What a result says about the machine it was measured on.

use std::{path::Path, process::Command};

use spul_protocol::performance::{Arch, Machine};

/// This machine.
pub fn here() -> Result<Machine, String> {
    let cores = std::thread::available_parallelism()
        .map_err(|e| format!("cannot count the processors: {e}"))?;
    let (processor, memory_bytes, os) = if cfg!(windows) {
        windows(&powershell(DESCRIBE, "")?)?
    } else if cfg!(target_os = "macos") {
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
        runner: runner(&std::env::var("RUNNER_ENVIRONMENT").unwrap_or_default()),
        processor,
        cores: cores.get() as u32,
        memory_bytes,
        os,
        arch: arch(std::env::consts::ARCH)?,
    })
}

/// The Linux machine a CI job ran on, from the files that
/// .github/actions/setup kept of it in `dir`.
pub fn kept(dir: &Path) -> Result<Machine, String> {
    let read = |name: &str| read(dir.join(name));
    let (processor, memory_bytes, os) =
        linux(&read("cpuinfo")?, &read("meminfo")?, &read("os-release")?)?;
    Ok(Machine {
        runner: runner(read("runner-environment")?.trim()),
        processor,
        cores: read("cores")?
            .trim()
            .parse()
            .map_err(|e| format!("cannot read cores: {e}"))?,
        memory_bytes,
        os,
        arch: arch(read("arch")?.trim())?,
    })
}

/// Whose a machine is, by GitHub's word for it: GitHub's in its hosted jobs,
/// one's own in its self-hosted ones, and `local` anywhere else.
fn runner(environment: &str) -> String {
    match environment {
        "github-hosted" | "self-hosted" => environment,
        _ => "local",
    }
    .to_owned()
}

fn arch(name: &str) -> Result<Arch, String> {
    match name {
        "x86_64" => Ok(Arch::X86_64),
        "aarch64" => Ok(Arch::Aarch64),
        other => Err(format!("no name for the architecture {other}")),
    }
}

fn read(path: impl AsRef<Path>) -> Result<String, String> {
    let path = path.as_ref();
    std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn said(command: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(command)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {command}: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Has Windows say its processor, its memory in bytes and its name, a line each.
const DESCRIBE: &str = "(Get-CimInstance Win32_Processor | Select-Object -First 1).Name
(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory
$os = Get-CimInstance Win32_OperatingSystem
\"$($os.Caption) $($os.Version)\"";

fn windows(described: &str) -> Result<(String, u64, String), String> {
    let lines: Vec<&str> = described.lines().map(str::trim).collect();
    let [processor, memory, os] = lines[..] else {
        return Err(format!("Windows described itself as {described:?}"));
    };
    let memory = memory
        .parse()
        .map_err(|e| format!("cannot read the memory {memory:?}: {e}"))?;
    Ok((processor.to_owned(), memory, os.to_owned()))
}

/// What a PowerShell script prints, which finds `given` in $env:GIVEN: what
/// Windows says of itself, it says there.
pub(crate) fn powershell(script: &str, given: &str) -> Result<String, String> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("GIVEN", given)
        // Started from PowerShell 7, this one would look for its modules there.
        .env_remove("PSModulePath")
        .output()
        .map_err(|e| format!("cannot run powershell: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("powershell: {}", said.trim()));
    }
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
    fn windows_names_its_processor_memory_and_system() {
        let said = "AMD EPYC 7763 64-Core Processor                \r\n17175511040\r\n\
                    Microsoft Windows Server 2025 Datacenter 10.0.26100\r\n";
        let (processor, memory, os) = windows(said).unwrap();
        assert_eq!(processor, "AMD EPYC 7763 64-Core Processor");
        assert_eq!(memory, 17_175_511_040);
        assert_eq!(os, "Microsoft Windows Server 2025 Datacenter 10.0.26100");
        assert!(windows("").is_err());
    }

    #[test]
    fn a_machine_is_read_back_from_what_a_job_kept() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [
            ("cpuinfo", "model name\t: AMD EPYC 7763 64-Core Processor\n"),
            ("meminfo", "MemTotal:       16379472 kB\n"),
            ("os-release", "PRETTY_NAME=\"Ubuntu 24.04.3 LTS\"\n"),
            ("cores", "4\n"),
            ("arch", "x86_64\n"),
            ("runner-environment", "github-hosted\n"),
        ] {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let machine = kept(dir.path()).unwrap();
        assert_eq!(
            (machine.runner.as_str(), machine.cores),
            ("github-hosted", 4)
        );
        assert_eq!(machine.arch, Arch::X86_64);
    }

    #[test]
    fn this_machine_can_be_described() {
        let machine = here().unwrap();
        assert!(machine.cores >= 1 && machine.memory_bytes > 1 << 20);
        assert!(!machine.processor.is_empty() && !machine.os.is_empty());
    }
}
