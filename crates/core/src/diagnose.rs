//! Checks Windows for settings that slow downloads down. Nothing changes without a click.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub good: bool,
    pub title: String,
    pub detail: String,
    pub fix: Option<Fix>,
}

/// The only changes the app can make, each with its opposite.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fix {
    AutoTuningOn,
    AutoTuningOff,
    AutoTuningRestricted,
    AutoTuningHighlyRestricted,
    RssOn,
    RssOff,
}

impl Fix {
    fn argument(self) -> &'static str {
        match self {
            Fix::AutoTuningOn => "autotuninglevel=normal",
            Fix::AutoTuningOff => "autotuninglevel=disabled",
            Fix::AutoTuningRestricted => "autotuninglevel=restricted",
            Fix::AutoTuningHighlyRestricted => "autotuninglevel=highlyrestricted",
            Fix::RssOn => "rss=enabled",
            Fix::RssOff => "rss=disabled",
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Report {
    tuning: String,
    rss: String,
    /// Name, wireless, physical, bits per second of the adapter that reaches the internet.
    name: String,
    wireless: bool,
    physical: bool,
    speed: u64,
}

// Property names and enum values are the same in every Windows language, unlike netsh output.
const SCRIPT: &str = "$ErrorActionPreference='SilentlyContinue'
$t = Get-NetTCPSetting -SettingName Internet
$level = if (\"$($t.AutoTuningLevelEffective)\" -eq 'GroupPolicy') { $t.AutoTuningLevelGroupPolicy } else { $t.AutoTuningLevelLocal }
$i = (Find-NetRoute -RemoteIPAddress 1.1.1.1 | Select-Object -First 1).InterfaceIndex
$a = Get-NetAdapter -InterfaceIndex $i
@{ tuning = \"$level\"; rss = \"$((Get-NetOffloadGlobalSetting).ReceiveSideScaling)\"; name = \"$($a.Name)\"
   wireless = ($a.NdisPhysicalMedium -eq 9); physical = [bool]$a.HardwareInterface; speed = [uint64]$a.ReceiveLinkSpeed } | ConvertTo-Json";

fn powershell(script: &str) -> std::io::Result<std::process::Output> {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut c = std::process::Command::new(format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"));
    c.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // No console window.
    c.output()
}

/// Takes a few seconds.
pub fn diagnose() -> Result<Vec<Finding>, String> {
    let out = powershell(SCRIPT).map_err(|e| e.to_string())?;
    let report = serde_json::from_slice(&out.stdout).map_err(|_| "Windows did not report its network settings.")?;
    Ok(advise(&report, &wormhole_engine::nic::list().into_iter().map(|n| n.name).collect::<Vec<_>>()))
}

fn advise(r: &Report, networks: &[String]) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut add = |good, title: &str, detail: String, fix| out.push(Finding { good, title: title.into(), detail, fix });
    match r.tuning.as_str() {
        "Normal" | "Experimental" => add(true, "Receive window tuning is on", String::new(), None),
        "" => {}
        other => add(
            false,
            "Receive window tuning is limited",
            format!("Windows has it set to \"{other}\", which caps the speed of every connection. \"Normal\" is the Windows default."),
            Some(Fix::AutoTuningOn),
        ),
    }
    match r.rss.as_str() {
        "Enabled" => add(true, "Network work is spread over all processor cores", String::new(), None),
        "Disabled" => add(
            false,
            "Network work runs on one processor core",
            "Turning on receive-side scaling can help on very fast lines.".into(),
            Some(Fix::RssOn),
        ),
        _ => {}
    }
    let mbps = r.speed / 1_000_000;
    if r.name.is_empty() {
        add(false, "No internet connection found", String::new(), None);
    } else if !r.physical {
        let detail = "Encryption and the detour through its server can lower speed. Try a download without it to compare.";
        add(false, &format!("Traffic goes through \"{}\", probably a VPN", r.name), detail.into(), None);
    } else if r.wireless && mbps < 300 {
        let detail = "Moving closer to the router, using its 5 or 6 GHz network, or plugging in a cable could be faster.";
        add(false, &format!("The Wi-Fi link is only {mbps} Mbps"), detail.into(), None);
    } else if !r.wireless && (1..1000).contains(&mbps) {
        let detail = "A damaged or old cable, or an old router port, often causes this.";
        add(false, &format!("The cable link is only {mbps} Mbps"), detail.into(), None);
    } else if mbps > 0 {
        add(true, &format!("The link to your router runs at {mbps} Mbps"), String::new(), None);
    }
    if networks.len() > 1 {
        let detail = "Turn on \"Use all networks at once\" in Settings to add their speeds together.";
        add(true, &format!("{} networks are connected: {}", networks.len(), networks.join(", ")), detail.into(), None);
    }
    out
}

/// Applies one change after Windows asks for administrator approval. Returns what undoes it.
pub fn apply(fix: Fix) -> Result<Option<Fix>, String> {
    let before = powershell(SCRIPT).ok().and_then(|o| serde_json::from_slice::<Report>(&o.stdout).ok()).unwrap_or_default();
    // Exit code 5 stands for "the user said no".
    let script = format!(
        "try {{ $p = Start-Process \"$env:SystemRoot\\System32\\netsh.exe\" -ArgumentList 'interface tcp set global {}' \
         -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ErrorAction Stop; exit $p.ExitCode }} catch {{ exit 5 }}",
        fix.argument()
    );
    match powershell(&script).map_err(|e| e.to_string())?.status.code() {
        Some(0) => Ok(undo(fix, &before)),
        Some(5) => Err("Nothing was changed, because permission was not given.".into()),
        _ => Err("Windows refused the change.".into()),
    }
}

fn undo(fix: Fix, before: &Report) -> Option<Fix> {
    if matches!(fix, Fix::RssOn | Fix::RssOff) {
        return match before.rss.as_str() {
            "Enabled" => Some(Fix::RssOn),
            "Disabled" => Some(Fix::RssOff),
            _ => None,
        };
    }
    match before.tuning.as_str() {
        "Normal" => Some(Fix::AutoTuningOn),
        "Disabled" => Some(Fix::AutoTuningOff),
        "Restricted" => Some(Fix::AutoTuningRestricted),
        "HighlyRestricted" => Some(Fix::AutoTuningHighlyRestricted),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(tuning: &str, rss: &str, wireless: bool, physical: bool, mbps: u64) -> Report {
        Report { tuning: tuning.into(), rss: rss.into(), name: "Net".into(), wireless, physical, speed: mbps * 1_000_000 }
    }

    #[test]
    fn a_healthy_pc_gets_no_warnings() {
        let f = advise(&report("Normal", "Enabled", true, true, 1201), &["Wi-Fi".into()]);
        assert!(f.len() == 3 && f.iter().all(|f| f.good && f.fix.is_none()), "{f:?}");
    }

    #[test]
    fn problems_are_reported_and_can_be_undone() {
        let r = report("Disabled", "Disabled", true, true, 72);
        let f = advise(&r, &[]);
        assert!(f.iter().all(|f| !f.good));
        assert_eq!(f.iter().filter_map(|f| f.fix).collect::<Vec<_>>(), [Fix::AutoTuningOn, Fix::RssOn]);
        assert_eq!((undo(Fix::AutoTuningOn, &r), undo(Fix::RssOn, &r)), (Some(Fix::AutoTuningOff), Some(Fix::RssOff)));
        assert!(advise(&report("Normal", "Enabled", false, false, 0), &[])[2].title.contains("VPN"));
    }

    #[cfg(windows)]
    #[test]
    fn reads_this_pc() {
        assert!(!diagnose().unwrap().is_empty());
    }
}
