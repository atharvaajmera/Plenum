use sha2::{Digest, Sha256};

pub type Result<T> = std::result::Result<T, String>;

pub fn same_program(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right) || left.to_lowercase() == right.to_lowercase()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Install,
    Uninstall,
    Check,
}

impl Action {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "Install" => Ok(Self::Install),
            "Uninstall" => Ok(Self::Uninstall),
            "Check" => Ok(Self::Check),
            _ => Err("Expected Install, Uninstall or Check.".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Install => "Install",
            Self::Uninstall => "Uninstall",
            Self::Check => "Check",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub program: String,
    pub protocol: i32,
    pub local_ports: String,
    pub remote_ports: String,
    pub local_addresses: String,
    pub remote_addresses: String,
    pub profiles: i32,
    pub enabled: bool,
    pub inbound: bool,
    pub allow: bool,
    pub edge_traversal: bool,
    pub service: String,
    pub interface_types: String,
}

impl Rule {
    fn matches(&self, expected: &Self) -> bool {
        same_program(&self.program, &expected.program)
            && self.protocol == expected.protocol
            && (self.local_ports == expected.local_ports
                || (expected.local_ports == "*" && any(&self.local_ports)))
            && any(&self.remote_ports)
            && any(&self.local_addresses)
            && self.remote_addresses.eq_ignore_ascii_case("LocalSubnet")
            && self.profiles == 2 // NET_FW_PROFILE2_PRIVATE, never Public/Domain
            && self.enabled
            && self.inbound
            && self.allow
            && !self.edge_traversal
            && self.service.is_empty()
            && self.interface_types.eq_ignore_ascii_case("All")
    }
}

fn any(value: &str) -> bool {
    value.is_empty() || value == "*" || value.eq_ignore_ascii_case("Any")
}

pub fn expected_rules(program: &str) -> [(Rule, String); 2] {
    // Preserve the earlier PowerShell path hash for ASCII Windows paths.
    let hash = Sha256::digest(program.to_lowercase().as_bytes());
    let id: String = hash[..12].iter().map(|b| format!("{b:02X}")).collect();
    [
        ("Plenum-LAN-TCP-Private", "Plenum LAN TCP (Private)", 6, "*"),
        (
            "Plenum-Discovery-UDP-Private",
            "Plenum Discovery UDP (Private)",
            17,
            "41820",
        ),
    ]
    .map(|(prefix, label, protocol, ports)| {
        (
            Rule {
                name: format!("{prefix}-{id}"),
                program: program.into(),
                protocol,
                local_ports: ports.into(),
                remote_ports: "*".into(),
                local_addresses: "*".into(),
                remote_addresses: "LocalSubnet".into(),
                profiles: 2,
                enabled: true,
                inbound: true,
                allow: true,
                edge_traversal: false,
                service: String::new(),
                interface_types: "All".into(),
            },
            // COM Name is NetSecurity DisplayName, not its internal Name. Look
            // up the previous helper's friendly name to avoid duplicate rules/UAC.
            format!("{label} - {program}"),
        )
    })
}

pub trait Store {
    fn get(&self, name: &str) -> Result<Option<Rule>>;
    fn put(&mut self, rule: &Rule) -> Result<()>;
    fn remove(&mut self, name: &str, program: &str) -> Result<()>;
}

#[derive(Debug)]
pub enum Change {
    Put(Rule),
    Remove(String),
}

// Read both rules and check ownership BEFORE making any changes. Query errors
// are failures, never "not found". A Check action uses this plan without writes.
pub fn plan(store: &impl Store, action: Action, program: &str) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for (expected, legacy_name) in expected_rules(program) {
        let mut found = false;
        for name in [&expected.name, &legacy_name] {
            if let Some(existing) = store.get(name)? {
                found = true;
                if !same_program(&existing.program, program) {
                    return Err(format!(
                        "Refusing to modify another executable's rule: {name}"
                    ));
                }
                if action == Action::Uninstall {
                    changes.push(Change::Remove(name.clone()));
                } else if !existing.matches(&expected) {
                    let mut repaired = expected.clone();
                    repaired.name = name.clone();
                    changes.push(Change::Put(repaired));
                }
            }
        }
        if !found && action != Action::Uninstall {
            changes.push(Change::Put(expected));
        }
    }
    Ok(changes)
}

pub fn apply(store: &mut impl Store, action: Action, program: &str) -> Result<()> {
    if action == Action::Check {
        return Err("Check is read-only.".into());
    }
    for change in plan(store, action, program)? {
        match change {
            Change::Put(rule) => store.put(&rule)?,
            Change::Remove(name) => store.remove(&name, program)?,
        }
    }
    if !plan(store, action, program)?.is_empty() {
        return Err("Firewall setup could not be verified.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const PROGRAM: &str = r"C:\Users\Test User's account\Plenum\desktop.exe";
    #[derive(Default)]
    struct Mock {
        rules: BTreeMap<String, Rule>,
        writes: usize,
        fail_read: bool,
        fail_write: bool,
        ignore_write: bool,
    }
    impl Store for Mock {
        fn get(&self, name: &str) -> Result<Option<Rule>> {
            if self.fail_read {
                return Err("Simulated query failure".into());
            }
            Ok(self.rules.get(name).cloned())
        }
        fn put(&mut self, rule: &Rule) -> Result<()> {
            if self.fail_write {
                return Err("Simulated policy/access denial".into());
            }
            self.writes += 1;
            if !self.ignore_write {
                self.rules.insert(rule.name.clone(), rule.clone());
            }
            Ok(())
        }
        fn remove(&mut self, name: &str, _program: &str) -> Result<()> {
            if self.fail_write {
                return Err("Simulated policy/access denial".into());
            }
            self.writes += 1;
            self.rules.remove(name);
            Ok(())
        }
    }

    #[test]
    fn scope_is_private_local_subnet_and_executable_specific() {
        let rules = expected_rules(PROGRAM);
        assert_eq!(rules[0].0.protocol, 6);
        assert_eq!(rules[0].0.local_ports, "*");
        assert_eq!(rules[1].0.protocol, 17);
        assert_eq!(rules[1].0.local_ports, "41820");
        for (rule, _) in rules {
            assert_eq!(rule.program, PROGRAM);
            assert_eq!(rule.profiles, 2);
            assert_eq!(rule.remote_addresses, "LocalSubnet");
            assert!(rule.enabled && rule.inbound && rule.allow && !rule.edge_traversal);
        }
    }

    #[test]
    fn check_is_read_only_and_install_is_idempotent() {
        let mut store = Mock::default();
        assert_eq!(plan(&store, Action::Check, PROGRAM).unwrap().len(), 2);
        assert_eq!(store.writes, 0);
        assert!(apply(&mut store, Action::Check, PROGRAM).is_err());
        apply(&mut store, Action::Install, PROGRAM).unwrap();
        assert!(plan(&store, Action::Check, PROGRAM).unwrap().is_empty());
        apply(&mut store, Action::Install, PROGRAM).unwrap();
        assert_eq!(store.writes, 2);
    }

    #[test]
    fn previous_powershell_rules_need_no_duplicate_or_elevation() {
        let mut store = Mock::default();
        for (mut rule, legacy_name) in expected_rules(PROGRAM) {
            rule.name = legacy_name;
            store.rules.insert(rule.name.clone(), rule);
        }
        assert!(plan(&store, Action::Install, PROGRAM).unwrap().is_empty());
        apply(&mut store, Action::Install, PROGRAM).unwrap();
        assert_eq!(store.writes, 0);
        apply(&mut store, Action::Uninstall, PROGRAM).unwrap();
        assert!(store.rules.is_empty());
    }

    #[test]
    fn install_repairs_scope_ports_and_disabled_rules() {
        let mut store = Mock::default();
        apply(&mut store, Action::Install, PROGRAM).unwrap();
        for rule in store.rules.values_mut() {
            rule.profiles = 4;
            rule.remote_addresses = "*".into();
            rule.enabled = false;
            rule.local_ports = "8080".into();
            rule.edge_traversal = true;
        }
        assert_eq!(plan(&store, Action::Install, PROGRAM).unwrap().len(), 2);
        apply(&mut store, Action::Install, PROGRAM).unwrap();
        assert!(plan(&store, Action::Check, PROGRAM).unwrap().is_empty());
    }

    #[test]
    fn uninstall_preserves_other_installations_and_unrelated_rules() {
        let mut store = Mock::default();
        let other = r"C:\Program Files\Plenum\desktop.exe";
        apply(&mut store, Action::Install, PROGRAM).unwrap();
        apply(&mut store, Action::Install, other).unwrap();
        let mut unrelated = expected_rules(PROGRAM)[0].0.clone();
        unrelated.name = "Plenum-LAN-TCP-Private-Diagnostic-20261106".into();
        store.rules.insert(unrelated.name.clone(), unrelated);
        apply(&mut store, Action::Uninstall, PROGRAM).unwrap();
        assert_eq!(store.rules.len(), 3);
        assert!(plan(&store, Action::Install, other).unwrap().is_empty());
        let writes = store.writes;
        apply(&mut store, Action::Uninstall, PROGRAM).unwrap();
        assert_eq!(store.writes, writes);
    }

    #[test]
    fn ownership_conflicts_are_rejected_before_any_write() {
        for action in [Action::Install, Action::Uninstall] {
            let mut store = Mock::default();
            let mut foreign = expected_rules(PROGRAM)[1].0.clone();
            foreign.program = r"C:\Unrelated\app.exe".into();
            store.rules.insert(foreign.name.clone(), foreign);
            assert!(apply(&mut store, action, PROGRAM).is_err());
            assert_eq!(store.writes, 0);
        }
    }

    #[test]
    fn query_write_and_verification_failures_propagate() {
        let mut store = Mock {
            fail_read: true,
            ..Mock::default()
        };
        assert!(plan(&store, Action::Install, PROGRAM).is_err());
        store.fail_read = false;
        store.fail_write = true;
        assert!(apply(&mut store, Action::Install, PROGRAM).is_err());
        store.fail_write = false;
        store.ignore_write = true;
        assert!(apply(&mut store, Action::Install, PROGRAM).is_err());
    }

    #[test]
    fn path_hash_is_case_insensitive_and_path_specific() {
        assert_eq!(
            expected_rules(PROGRAM)[0].0.name,
            expected_rules(&PROGRAM.to_lowercase())[0].0.name
        );
        assert_ne!(
            expected_rules(PROGRAM)[0].0.name,
            expected_rules(r"C:\Other\desktop.exe")[0].0.name
        );
        assert!(Action::parse("Invalid").is_err());
        assert_eq!(
            Action::parse(Action::Check.as_str()).unwrap(),
            Action::Check
        );
        assert!(same_program(
            r"C:\PLÉNUM\desktop.exe",
            r"c:\plénum\DESKTOP.EXE"
        ));
    }
}
