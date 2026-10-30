//! Analysis plugins (ADR 0025): built-in follow-ups that run when an image's
//! current analysis tags trigger them, and add tags of their own.
//!
//! Results are stored as scores; [`Plugin::tags`] turns them into tags when
//! the projection is built, so a cutoff change needs no new model run.

use std::collections::BTreeMap;

/// Per-question probabilities, or a computed value such as the Moon's
/// elongation, keyed by name.
pub type Scores = BTreeMap<String, f64>;

/// One yes/no question. `tag` is added when the probability of `true`
/// reaches `cutoff`; questions without a tag are asked only because the
/// cutoffs were measured with the whole set.
#[derive(Debug)]
pub struct Question {
    pub key: &'static str,
    pub text: &'static str,
    pub tag: Option<(&'static str, f64)>,
}

/// Questions asked of the active model in one request.
#[derive(Debug)]
pub struct QuestionSet {
    /// Opens the prompt.
    pub lead: &'static str,
    pub rules: &'static str,
    pub questions: &'static [Question],
    /// Tags are added only while this question's probability reaches its cutoff.
    pub gate: Option<(&'static str, f64)>,
}

#[derive(Debug)]
pub enum PluginKind {
    /// Asked of the active model in a persisted `ai_plugin` job.
    Questions(QuestionSet),
    /// The Moon's phase from the capture time; needs no model.
    MoonPhase,
}

#[derive(Debug)]
pub struct Plugin {
    pub id: &'static str,
    pub name: &'static str,
    /// What the plugin tags, in words the interface can show.
    pub summary: &'static str,
    /// Changes only when the questions or the computation change.
    pub result_version: u32,
    pub trigger: Trigger,
    pub kind: PluginKind,
}

/// How a plugin recognizes its subject among the current AI tags.
#[derive(Debug)]
pub enum Trigger {
    /// A tag contains one of these phrases.
    Contains(&'static [&'static str]),
    /// A tag contains this whole word.
    Word(&'static str),
}

impl Trigger {
    fn matches(&self, tag: &str) -> bool {
        match self {
            Self::Contains(phrases) => phrases.iter().any(|phrase| tag.contains(phrase)),
            Self::Word(word) => tag
                .split(|c: char| !c.is_alphanumeric())
                .any(|part| part == *word),
        }
    }
}

pub const AURORA: Plugin = Plugin {
    id: "aurora",
    name: "Aurora colour",
    summary: "Tags green aurora and red aurora",
    result_version: 1,
    trigger: Trigger::Contains(&["aurora", "northern light", "southern light"]),
    kind: PluginKind::Questions(QuestionSet {
        lead: "Look at the sky in this photograph and answer each question with true or false.",
        rules: "Judge only the aurora, not light from cities, the moon, twilight, or clouds. \
                Answer false when you are not sure.",
        // The experiment's question set, byte for byte: each probability
        // depends on every question asked with it.
        questions: &[
            Question {
                key: "aurora",
                text: "Is an aurora (northern or southern lights) clearly visible?",
                tag: None,
            },
            Question {
                key: "band",
                text: "Is the aurora a distinct band or ribbon of light, not a shapeless glow?",
                tag: None,
            },
            Question {
                key: "arc",
                text: "Is the aurora a single smooth, even arc across the sky, without folds or rays?",
                tag: None,
            },
            Question {
                key: "curtain",
                text: "Does the aurora hang like a curtain or drapery, with folds along a band?",
                tag: None,
            },
            Question {
                key: "rays",
                text: "Are separate vertical rays, streaks, or pillars visible in the aurora?",
                tag: None,
            },
            Question {
                key: "corona",
                text: "Do the aurora's rays converge toward one point overhead?",
                tag: None,
            },
            Question {
                key: "diffuse",
                text: "Is the aurora only a soft, patchy glow with no visible structure?",
                tag: None,
            },
            Question {
                key: "green",
                text: "Is any part of the aurora itself green?",
                tag: Some(("green aurora", 0.5)),
            },
            Question {
                key: "red",
                text: "Is any part of the aurora itself red?",
                tag: Some(("red aurora", 0.08)),
            },
            Question {
                key: "purple",
                text: "Is any part of the aurora itself purple or pink?",
                tag: None,
            },
        ],
        gate: Some(("aurora", 0.5)),
    }),
};

pub const MOON: Plugin = Plugin {
    id: "moon",
    name: "Moon phase",
    summary: "Tags the Moon's phase from the capture time",
    result_version: 1,
    trigger: Trigger::Word("moon"),
    kind: PluginKind::MoonPhase,
};

/// Every plugin, in display order.
pub const PLUGINS: [&Plugin; 2] = [&AURORA, &MOON];

/// The score key of a computed Moon phase.
pub const ELONGATION: &str = "elongation";

#[must_use]
pub fn plugin(id: &str) -> Option<&'static Plugin> {
    PLUGINS.into_iter().find(|plugin| plugin.id == id)
}

impl Plugin {
    /// Whether any of the normalized AI tags names this plugin's subject.
    #[must_use]
    pub fn triggered_by<S: AsRef<str>>(&self, ai_tags: &[S]) -> bool {
        ai_tags.iter().any(|tag| self.trigger.matches(tag.as_ref()))
    }

    /// The tags these scores earn. Missing scores earn nothing.
    #[must_use]
    pub fn tags(&self, scores: &Scores) -> Vec<&'static str> {
        match &self.kind {
            PluginKind::Questions(set) => {
                if let Some((key, cutoff)) = set.gate
                    && scores.get(key).is_none_or(|p| *p < cutoff)
                {
                    return Vec::new();
                }
                set.questions
                    .iter()
                    .filter_map(|question| {
                        let (tag, cutoff) = question.tag?;
                        (scores.get(question.key)? >= &cutoff).then_some(tag)
                    })
                    .collect()
            }
            PluginKind::MoonPhase => scores
                .get(ELONGATION)
                .map(|elongation| moon_phase_name(*elongation))
                .into_iter()
                .collect(),
        }
    }

    /// Every tag this plugin can add.
    #[must_use]
    pub fn possible_tags(&self) -> Vec<&'static str> {
        match &self.kind {
            PluginKind::Questions(set) => set
                .questions
                .iter()
                .filter_map(|question| question.tag.map(|(tag, _)| tag))
                .collect(),
            PluginKind::MoonPhase => MOON_PHASES.to_vec(),
        }
    }
}

const MOON_PHASES: [&str; 8] = [
    "new moon",
    "waxing crescent",
    "first quarter",
    "waxing gibbous",
    "full moon",
    "waning gibbous",
    "last quarter",
    "waning crescent",
];

/// The Moon's elongation from the Sun in degrees, 0–360, at a Unix time:
/// 0 is new, 90 first quarter, 180 full, 270 last quarter. Uses the
/// low-precision phase-angle series of Meeus, *Astronomical Algorithms*
/// ch. 48, good to a fraction of a degree.
#[must_use]
pub fn moon_elongation(unix_seconds: i64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let julian_day = unix_seconds as f64 / 86_400.0 + 2_440_587.5;
    let t = (julian_day - 2_451_545.0) / 36_525.0;
    let d = (297.850_192_1 + 445_267.111_403_4 * t).to_radians();
    let m = (357.529_109_2 + 35_999.050_290_9 * t).to_radians();
    let m_moon = (134.963_396_4 + 477_198.867_505_5 * t).to_radians();
    let phase_angle = 180.0 - d.to_degrees() - 6.289 * m_moon.sin() + 2.100 * m.sin()
        - 1.274 * (2.0 * d - m_moon).sin()
        - 0.658 * (2.0 * d).sin()
        - 0.214 * (2.0 * m_moon).sin()
        - 0.110 * d.sin();
    (180.0 - phase_angle).rem_euclid(360.0)
}

/// One of eight phase names, each covering 45° of elongation centred on
/// new, quarter, and full Moon.
#[must_use]
pub fn moon_phase_name(elongation: f64) -> &'static str {
    let octant = ((elongation.rem_euclid(360.0) + 22.5) / 45.0).floor();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    MOON_PHASES[octant as usize % 8]
}

#[cfg(test)]
mod tests {
    use super::{
        AURORA, ELONGATION, MOON, PLUGINS, Scores, moon_elongation, moon_phase_name, plugin,
    };

    fn scores(pairs: &[(&str, f64)]) -> Scores {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    }

    #[test]
    fn triggers_read_the_ai_tags() {
        assert!(AURORA.triggered_by(&["night sky", "aurora borealis"]));
        assert!(AURORA.triggered_by(&["northern lights"]));
        assert!(!AURORA.triggered_by(&["night sky", "stars"]));
        assert!(MOON.triggered_by(&["full moon", "clouds"]));
        assert!(MOON.triggered_by(&["moon"]));
        assert!(!MOON.triggered_by(&["moonlight", "honeymoon"]));
        assert!(plugin("aurora").is_some());
        assert!(plugin("nope").is_none());
        let mut ids: Vec<_> = PLUGINS.iter().map(|p| p.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), PLUGINS.len());
    }

    #[test]
    fn aurora_tags_follow_the_validated_cutoffs() {
        let red = scores(&[("aurora", 0.92), ("green", 0.99), ("red", 0.103)]);
        assert_eq!(AURORA.tags(&red), ["green aurora", "red aurora"]);
        let faint_red = scores(&[("aurora", 0.92), ("green", 0.99), ("red", 0.029)]);
        assert_eq!(AURORA.tags(&faint_red), ["green aurora"]);
        // Purple and shapes are stored but never tagged.
        let purple = scores(&[("aurora", 0.9), ("purple", 0.97), ("rays", 0.9)]);
        assert!(AURORA.tags(&purple).is_empty());
        // No colour without a confirmed aurora.
        let doubtful = scores(&[("aurora", 0.3), ("green", 0.99), ("red", 0.9)]);
        assert!(AURORA.tags(&doubtful).is_empty());
        assert!(AURORA.tags(&Scores::new()).is_empty());
        assert_eq!(AURORA.possible_tags(), ["green aurora", "red aurora"]);
    }

    #[test]
    fn moon_phases_match_published_dates() {
        // Published phase times (UTC): full 2024-04-23 23:49, new
        // 2024-04-08 18:21 (the North American eclipse), first quarter
        // 2024-04-15 19:13, last quarter 2024-05-01 11:27.
        let full = moon_elongation(1_713_916_140);
        assert!((full - 180.0).abs() < 1.0, "{full}");
        let new = moon_elongation(1_712_600_460);
        assert!(!(1.0..=359.0).contains(&new), "{new}");
        let first = moon_elongation(1_713_208_380);
        assert!((first - 90.0).abs() < 1.0, "{first}");
        let last = moon_elongation(1_714_562_820);
        assert!((last - 270.0).abs() < 1.0, "{last}");
    }

    #[test]
    fn phase_names_cover_the_circle() {
        assert_eq!(moon_phase_name(0.0), "new moon");
        assert_eq!(moon_phase_name(359.0), "new moon");
        assert_eq!(moon_phase_name(22.4), "new moon");
        assert_eq!(moon_phase_name(22.6), "waxing crescent");
        assert_eq!(moon_phase_name(90.0), "first quarter");
        assert_eq!(moon_phase_name(135.0), "waxing gibbous");
        assert_eq!(moon_phase_name(180.0), "full moon");
        assert_eq!(moon_phase_name(225.0), "waning gibbous");
        assert_eq!(moon_phase_name(270.0), "last quarter");
        assert_eq!(moon_phase_name(315.0), "waning crescent");
        assert_eq!(MOON.tags(&scores(&[(ELONGATION, 180.0)])), ["full moon"]);
        assert!(MOON.tags(&Scores::new()).is_empty());
        assert_eq!(MOON.possible_tags().len(), 8);
    }
}
