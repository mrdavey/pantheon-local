use super::*;

// Friendly member words shared with Pantheon.talk.
const WORDS: &[&str] = &[
    "warrior",
    "gogetter",
    "trailblazer",
    "pathfinder",
    "builder",
    "explorer",
    "pioneer",
    "champion",
    "spark",
    "scout",
    "maker",
    "doer",
    "achiever",
    "navigator",
    "discoverer",
    "creator",
    "inventor",
    "solver",
    "dreamer",
    "helper",
    "teammate",
    "partner",
    "ally",
    "guide",
    "ranger",
    "voyager",
    "adventurer",
    "climber",
    "runner",
    "sprinter",
    "strider",
    "seeker",
    "thinker",
    "learner",
    "challenger",
    "catalyst",
    "motivator",
    "uplifter",
    "encourager",
    "organizer",
    "planner",
    "finisher",
    "activator",
    "energizer",
    "brightener",
    "connector",
    "collaborator",
    "supporter",
    "defender",
    "guardian",
    "prospector",
    "forerunner",
    "pacesetter",
    "pacemaker",
    "peacemaker",
    "bridgebuilder",
    "changemaker",
    "problemsolver",
    "groundbreaker",
    "wayfinder",
    "nevergiveup",
    "optimist",
];

fn member_name(base: &str, profiles: &Value) -> String {
    let start = rand::random_range(0..WORDS.len());
    for offset in 0usize.. {
        let word = WORDS[(start + offset) % WORDS.len()];
        let mut name = format!("{base}-{word}");
        if offset >= WORDS.len() {
            name.push_str(&format!("-{}", offset / WORDS.len() + 1));
        }
        if profiles.get(&name).is_none() {
            return name;
        }
    }
    unreachable!()
}

fn apply_settings(profile: &mut Value, settings: &Value) -> Result<()> {
    for key in ["model", "effort"] {
        let Some(value) = settings[key].as_str() else {
            continue;
        };
        let value = value.trim();
        if value == s(profile, key) {
            continue;
        }
        ensure!(
            value.len() <= 150 && !value.contains(['\n', '\r', '\0']),
            "invalid worker model setting"
        );
        ensure!(
            profile["kind"] != "custom",
            "this adapter manages its own model settings"
        );
        profile[key] = json!(value);
        profile[format!("benchmark_{key}")] = json!(value);
    }
    adapter::validate(profile)
}

pub(super) fn correct_settings(
    profile: &mut Value,
    name: &str,
    field: &str,
    effective: &str,
) -> Option<String> {
    let previous = s(profile, field);
    if previous == effective {
        return None;
    }
    let describe = |value: &str| {
        if value.is_empty() {
            "the harness default".to_owned()
        } else {
            value.to_owned()
        }
    };
    let note = format!(
        "{name} changed {field} from {} to {}.",
        describe(previous),
        describe(effective)
    );
    profile[field] = json!(effective);
    profile[format!("benchmark_{field}")] = json!(effective);
    Some(note)
}

pub(super) fn record_corrections(run: &mut Value, title: &str, notices: &[String]) {
    if !notices.is_empty() {
        push(
            &mut run["conversation"],
            json!({"id":uid(),"role":"coordinator","text":format!("{title}\n\n{}",notices.join("\n\n"))}),
        );
    }
}

/// Keep the role distinct even when a worker uses the same configured profile.
pub(super) fn coordinator_member(profiles: &mut Value, source: &str, base: &str) -> Result<String> {
    let source_profile = profiles
        .get(source)
        .context("unknown coordinator profile")?;
    if source_profile["coordinator_profile"] == base {
        return Ok(source.into());
    }
    let stem = base.strip_suffix("-coordinator").unwrap_or(base);
    let mut name = format!("{stem}-coordinator");
    for n in 2.. {
        match profiles.get(&name) {
            Some(existing) if existing["coordinator_profile"] == base => return Ok(name),
            None => break,
            _ => name = format!("{stem}-{n}-coordinator"),
        }
    }
    let mut member = source_profile.clone();
    member["coordinator_profile"] = json!(base);
    profiles[&name] = member;
    Ok(name)
}

/// Expand per-run slots into the same named profiles used by every dispatch path.
pub(super) fn configure(input: &mut Value, profiles: &mut Value) -> Result<()> {
    ensure!(
        input["coordinator_settings"].is_null() || input["worker_pool"].is_array(),
        "coordinator settings require a worker pool"
    );
    if let Some(slots) = input["worker_pool"].as_array() {
        ensure!(
            input["workers"].is_null(),
            "choose either workers or a worker pool"
        );
        let mut ids = Vec::new();
        for slot in slots {
            let base = s(slot, "profile");
            let mut profile = profiles
                .get(base)
                .context("unknown worker profile")?
                .clone();
            apply_settings(&mut profile, slot)?;
            let id = if profile["kind"] != "custom"
                || ids.iter().any(|id| id == base)
                || base == s(input, "coordinator")
            {
                member_name(base, profiles)
            } else {
                base.to_owned()
            };
            profiles[&id] = profile;
            ids.push(id);
        }
        input["min_workers"] = json!(ids.len());
        input["workers"] = json!(ids);
    }
    if let Some(min) = input["min_workers"].as_u64() {
        let count = strings(&input["workers"])
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len();
        ensure!(
            min > 0 && min <= count as u64,
            "add enough worker agents to meet the minimum"
        );
    }
    let source = s(input, "coordinator");
    let base = input["coordinator_profile"]
        .as_str()
        .unwrap_or(source)
        .to_owned();
    let member = coordinator_member(profiles, source, &base)?;
    if input["coordinator_settings"].is_object() {
        apply_settings(&mut profiles[&member], &input["coordinator_settings"])?;
    }
    input["coordinator_profile"] = json!(base);
    input["coordinator"] = json!(member);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinator_alias_preserves_colliding_profile_and_survives_verification() -> Result<()> {
        let mut profiles = json!({"codex":{"kind":"codex","model":"lead"},"codex-coordinator":{"kind":"codex","model":"worker"}});
        let mut input = json!({"coordinator":"codex","workers":["codex-coordinator"]});
        configure(&mut input, &mut profiles)?;
        assert_eq!(input["coordinator"], "codex-2-coordinator");
        assert_eq!(profiles["codex-coordinator"]["model"], "worker");
        let saved = profiles.clone();
        configure(&mut input, &mut profiles)?;
        assert_eq!(input["coordinator"], "codex-2-coordinator");
        assert_eq!(saved, profiles);
        Ok(())
    }

    #[test]
    fn repeated_workers_keep_distinct_settings_and_coordinator_identity() -> Result<()> {
        let mut profiles = json!({"codex":{"kind":"codex","model":"original"},"codex-2":{"kind":"custom","executable":"test"},"ag":{"kind":"antigravity"}});
        let mut input = json!({"coordinator":"codex","min_workers":1,"coordinator_settings":{"model":"coordinator-only"},"worker_pool":[
            {"profile":"codex","model":"alpha","effort":"high"},{"profile":"codex","model":"beta","effort":"low"},
            {"profile":"ag","model":"first","effort":"medium"},{"profile":"ag","model":"second","effort":"high"}]});
        configure(&mut input, &mut profiles)?;
        let ids = strings(&input["workers"]);
        assert_eq!(
            ids.iter().collect::<std::collections::HashSet<_>>().len(),
            4
        );
        assert!(ids[..2].iter().all(|id| {
            id.strip_prefix("codex-")
                .is_some_and(|word| WORDS.contains(&word))
        }));
        assert_eq!(input["min_workers"], 4);
        let coordinator = s(&input, "coordinator");
        assert_eq!(coordinator, "codex-coordinator");
        assert_eq!(profiles["codex"]["model"], "original");
        assert_eq!(profiles[coordinator]["model"], "coordinator-only");
        assert_eq!(profiles[&ids[0]]["effort"], "high");
        assert_eq!(profiles[&ids[1]]["model"], "beta");
        assert_eq!(profiles[&ids[2]]["model"], "first");
        assert_eq!(profiles[&ids[3]]["effort"], "high");
        assert!(
            configure(
                &mut json!({"worker_pool":[{"profile":"missing"}]}),
                &mut profiles
            )
            .is_err()
        );
        assert!(
            configure(
                &mut json!({"workers":["codex"],"min_workers":2}),
                &mut profiles
            )
            .is_err()
        );
        Ok(())
    }
}
