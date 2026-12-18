//! Embedded educational assets; explicit allowlist, no source checkout required.
use std::{io, path::Path};
const FILES: &[(&str, &str)] = &[
    ("docs/examples/action-cinema/README.md", include_str!("../docs/examples/action-cinema/README.md")),
    ("docs/examples/action-cinema/course.json", include_str!("../docs/examples/action-cinema/course.json")),
    ("docs/examples/action-cinema/project.json", include_str!("../docs/examples/action-cinema/project.json")),
    ("docs/examples/action-cinema/production/story.md", include_str!("../docs/examples/action-cinema/production/story.md")),
    ("docs/examples/action-cinema/production/visual-bible.md", include_str!("../docs/examples/action-cinema/production/visual-bible.md")),
    ("docs/examples/action-cinema/production/resource-index.md", include_str!("../docs/examples/action-cinema/production/resource-index.md")),
    ("docs/examples/action-cinema/production/timeline.json", include_str!("../docs/examples/action-cinema/production/timeline.json")),
    ("docs/examples/action-cinema/production/evidence-template.md", include_str!("../docs/examples/action-cinema/production/evidence-template.md")),
    ("docs/examples/action-cinema/01-pillar-reveal/README.md", include_str!("../docs/examples/action-cinema/01-pillar-reveal/README.md")),
    ("docs/examples/action-cinema/01-pillar-reveal/starter.json", include_str!("../docs/examples/action-cinema/01-pillar-reveal/starter.json")),
    ("docs/examples/action-cinema/01-pillar-reveal/solution.json", include_str!("../docs/examples/action-cinema/01-pillar-reveal/solution.json")),
    ("docs/examples/action-cinema/02-time-study/README.md", include_str!("../docs/examples/action-cinema/02-time-study/README.md")),
    ("docs/examples/action-cinema/02-time-study/starter.json", include_str!("../docs/examples/action-cinema/02-time-study/starter.json")),
    ("docs/examples/action-cinema/02-time-study/solution.json", include_str!("../docs/examples/action-cinema/02-time-study/solution.json")),
    ("docs/examples/action-cinema/02-time-study/starter.composition.json", include_str!("../docs/examples/action-cinema/02-time-study/starter.composition.json")),
    ("docs/examples/action-cinema/02-time-study/solution.composition.json", include_str!("../docs/examples/action-cinema/02-time-study/solution.composition.json")),
    ("docs/examples/action-cinema/03-dojo-continuity/README.md", include_str!("../docs/examples/action-cinema/03-dojo-continuity/README.md")),
    ("docs/examples/action-cinema/03-dojo-continuity/starter.json", include_str!("../docs/examples/action-cinema/03-dojo-continuity/starter.json")),
    ("docs/examples/action-cinema/03-dojo-continuity/solution.json", include_str!("../docs/examples/action-cinema/03-dojo-continuity/solution.json")),
    ("docs/examples/action-cinema/03-dojo-continuity/starter.composition.json", include_str!("../docs/examples/action-cinema/03-dojo-continuity/starter.composition.json")),
    ("docs/examples/action-cinema/03-dojo-continuity/solution.composition.json", include_str!("../docs/examples/action-cinema/03-dojo-continuity/solution.composition.json")),
    ("docs/examples/action-cinema/04-station-duel/README.md", include_str!("../docs/examples/action-cinema/04-station-duel/README.md")),
    ("docs/examples/action-cinema/04-station-duel/starter.json", include_str!("../docs/examples/action-cinema/04-station-duel/starter.json")),
    ("docs/examples/action-cinema/04-station-duel/solution.json", include_str!("../docs/examples/action-cinema/04-station-duel/solution.json")),
    ("docs/examples/action-cinema/04-station-duel/starter.composition.json", include_str!("../docs/examples/action-cinema/04-station-duel/starter.composition.json")),
    ("docs/examples/action-cinema/04-station-duel/solution.composition.json", include_str!("../docs/examples/action-cinema/04-station-duel/solution.composition.json")),
    ("docs/examples/action-cinema/05-road-chase/README.md", include_str!("../docs/examples/action-cinema/05-road-chase/README.md")),
    ("docs/examples/action-cinema/05-road-chase/starter.json", include_str!("../docs/examples/action-cinema/05-road-chase/starter.json")),
    ("docs/examples/action-cinema/05-road-chase/solution.json", include_str!("../docs/examples/action-cinema/05-road-chase/solution.json")),
    ("docs/examples/action-cinema/05-road-chase/starter.composition.json", include_str!("../docs/examples/action-cinema/05-road-chase/starter.composition.json")),
    ("docs/examples/action-cinema/05-road-chase/solution.composition.json", include_str!("../docs/examples/action-cinema/05-road-chase/solution.composition.json")),
    ("docs/examples/action-cinema/06-narrative-continuity/README.md", include_str!("../docs/examples/action-cinema/06-narrative-continuity/README.md")),
    ("docs/examples/action-cinema/06-narrative-continuity/starter.json", include_str!("../docs/examples/action-cinema/06-narrative-continuity/starter.json")),
    ("docs/examples/action-cinema/06-narrative-continuity/solution.json", include_str!("../docs/examples/action-cinema/06-narrative-continuity/solution.json")),
    ("docs/examples/action-cinema/07-creative-proposals/README.md", include_str!("../docs/examples/action-cinema/07-creative-proposals/README.md")),
    ("docs/examples/action-cinema/08-director-workflow/README.md", include_str!("../docs/examples/action-cinema/08-director-workflow/README.md")),
    ("docs/examples/action-cinema/09-final-production/README.md", include_str!("../docs/examples/action-cinema/09-final-production/README.md")),
    ("docs/MANUAL.es.md", include_str!("../docs/MANUAL.es.md")),
];
pub fn export(destination: &Path) -> io::Result<usize> {
    let claim = crate::publish::DirClaim::claim(destination)?;
    for (name, content) in FILES {
        let path = claim.path().join(name);
        if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
        crate::publish::publish_bytes(&path, content.as_bytes())?;
    }
    claim.commit(crate::publish::DIR_COMPLETE_MARKER)?;
    Ok(FILES.len())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_json_parses_and_paths_are_unique() {
        let mut paths = std::collections::BTreeSet::new();
        for (path, content) in FILES {
            assert!(paths.insert(path));
            if path.ends_with(".json") {
                serde_json::from_str::<serde_json::Value>(content).unwrap();
            }
        }
    }
}
