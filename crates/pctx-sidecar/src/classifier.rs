use crate::tiers::EmbeddingProvider;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Intent categories emitted by the `StageId::Classify` pipeline stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptIntent {
    Edit,
    Debug,
    Research,
    Browser,
    Swarm,
    General,
}

impl PromptIntent {
    pub fn as_str(&self) -> &'static str {
        match self {
            PromptIntent::Edit => "edit",
            PromptIntent::Debug => "debug",
            PromptIntent::Research => "research",
            PromptIntent::Browser => "browser",
            PromptIntent::Swarm => "swarm",
            PromptIntent::General => "general",
        }
    }
}

impl std::fmt::Display for PromptIntent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Which classification layer produced the final intent decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClassificationSource {
    Layer1Heuristic,
    Layer2Onnx,
}

/// Result returned by [`IntentClassifier`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassificationResult {
    pub intent: PromptIntent,
    pub confidence: f32,
    pub source: ClassificationSource,
    pub scores: BTreeMap<PromptIntent, f32>,
}

/// Optional Layer 2 override hook that can supersede low-confidence Layer 1 results.
pub type OnnxOverrideHook<'a> =
    dyn Fn(&str, &dyn EmbeddingProvider) -> Option<(PromptIntent, f32)> + 'a;

/// Fast Layer 1 deterministic keyword/pattern intent classifier (< 1 ms)
/// with an optional Layer 2 ONNX override hook.
#[derive(Debug, Default, Clone)]
pub struct IntentClassifier {
    /// Layer 1 confidence threshold below which the Layer 2 hook is consulted.
    pub onnx_fallback_threshold: f32,
}

impl IntentClassifier {
    pub fn new() -> Self {
        Self {
            onnx_fallback_threshold: 0.55,
        }
    }

    pub fn with_threshold(onnx_fallback_threshold: f32) -> Self {
        Self {
            onnx_fallback_threshold: onnx_fallback_threshold.clamp(0.0, 1.0),
        }
    }

    /// Classify `prompt` using only the fast deterministic Layer 1 scorer.
    pub fn classify(&self, prompt: &str) -> ClassificationResult {
        let lower = prompt.to_ascii_lowercase();
        let tokens: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .filter(|s| !s.is_empty())
            .collect();

        let mut scores = BTreeMap::new();
        scores.insert(
            PromptIntent::Edit,
            score_intent(&lower, &tokens, EDIT_TERMS),
        );
        scores.insert(
            PromptIntent::Debug,
            score_intent(&lower, &tokens, DEBUG_TERMS),
        );
        scores.insert(
            PromptIntent::Research,
            score_intent(&lower, &tokens, RESEARCH_TERMS),
        );
        scores.insert(
            PromptIntent::Browser,
            score_intent(&lower, &tokens, BROWSER_TERMS),
        );
        scores.insert(
            PromptIntent::Swarm,
            score_intent(&lower, &tokens, SWARM_TERMS),
        );

        let (best_intent, best_score) = scores
            .iter()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(k, v)| (*k, *v))
            .unwrap_or((PromptIntent::General, 0.0));

        if best_score <= 0.0 {
            scores.insert(PromptIntent::General, 1.0);
            return ClassificationResult {
                intent: PromptIntent::General,
                confidence: 0.4,
                source: ClassificationSource::Layer1Heuristic,
                scores,
            };
        }

        let total: f32 = scores.values().sum::<f32>().max(best_score);
        let confidence = (best_score / total).clamp(0.0, 1.0);

        ClassificationResult {
            intent: best_intent,
            confidence,
            source: ClassificationSource::Layer1Heuristic,
            scores,
        }
    }

    /// Classify `prompt`, consulting the optional Layer 2 ONNX override hook when
    /// Layer 1 confidence falls below `onnx_fallback_threshold`.
    pub fn classify_with_override(
        &self,
        prompt: &str,
        embedder: Option<&dyn EmbeddingProvider>,
        onnx_hook: Option<&OnnxOverrideHook<'_>>,
    ) -> ClassificationResult {
        let base = self.classify(prompt);
        if base.confidence >= self.onnx_fallback_threshold {
            return base;
        }
        if let (Some(emb), Some(hook)) = (embedder, onnx_hook) {
            if let Some((intent, confidence)) = hook(prompt, emb) {
                let mut scores = base.scores;
                scores.insert(intent, confidence);
                return ClassificationResult {
                    intent,
                    confidence: confidence.clamp(0.0, 1.0),
                    source: ClassificationSource::Layer2Onnx,
                    scores,
                };
            }
        }
        base
    }
}

const EDIT_TERMS: &[(&str, f32)] = &[
    ("edit", 2.0),
    ("refactor", 2.0),
    ("rename", 1.8),
    ("implement", 1.8),
    ("add feature", 2.2),
    ("write", 1.2),
    ("modify", 1.8),
    ("update", 1.3),
    ("create", 1.3),
    ("patch", 1.6),
];

const DEBUG_TERMS: &[(&str, f32)] = &[
    ("debug", 2.2),
    ("fix", 1.8),
    ("bug", 2.0),
    ("error", 1.8),
    ("panic", 2.2),
    ("crash", 2.0),
    ("segfault", 2.5),
    ("stack trace", 2.5),
    ("failing test", 2.2),
    ("broken", 1.6),
    ("exception", 1.8),
    ("diagnose", 1.8),
];

const RESEARCH_TERMS: &[(&str, f32)] = &[
    ("explain", 1.8),
    ("research", 2.2),
    ("compare", 1.8),
    ("summarize", 1.8),
    ("how does", 2.2),
    ("what is", 1.8),
    ("why does", 1.8),
    ("documentation", 1.6),
    ("docs", 1.4),
    ("benchmark", 1.5),
    ("analyze", 1.5),
    ("overview", 1.6),
];

const BROWSER_TERMS: &[(&str, f32)] = &[
    ("browser", 2.5),
    ("navigate", 2.0),
    ("click", 2.0),
    ("webpage", 2.2),
    ("website", 2.0),
    ("cdp", 2.5),
    ("playwright", 2.5),
    ("dom", 1.8),
    ("screenshot", 2.0),
    ("login form", 2.2),
    ("axtree", 2.5),
    ("scrape", 2.0),
];

const SWARM_TERMS: &[(&str, f32)] = &[
    ("swarm", 2.5),
    ("subagent", 2.4),
    ("parallel", 1.8),
    ("delegate", 2.0),
    ("coordinate", 1.9),
    ("orchestrate", 2.0),
    ("workers", 1.8),
    ("multi-agent", 2.5),
    ("fan out", 2.2),
];

fn score_intent(lower: &str, tokens: &[&str], terms: &[(&str, f32)]) -> f32 {
    let mut score = 0.0_f32;
    for &(term, weight) in terms {
        if term.contains(' ') {
            if lower.contains(term) {
                score += weight;
            }
        } else if tokens.contains(&term) {
            score += weight;
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiers::HashEmbeddingProvider;

    #[test]
    fn classifies_all_core_intents() {
        let clf = IntentClassifier::new();

        assert_eq!(
            clf.classify("refactor the auth module and rename helper")
                .intent,
            PromptIntent::Edit
        );
        assert_eq!(
            clf.classify("fix panic stack trace in parser").intent,
            PromptIntent::Debug
        );
        assert_eq!(
            clf.classify("explain how does RRF ranking compare to BM25")
                .intent,
            PromptIntent::Research
        );
        assert_eq!(
            clf.classify("open browser navigate to webpage and click submit")
                .intent,
            PromptIntent::Browser
        );
        assert_eq!(
            clf.classify("delegate parallel workers via swarm orchestrate")
                .intent,
            PromptIntent::Swarm
        );
        assert_eq!(clf.classify("hello there").intent, PromptIntent::General);
    }

    #[test]
    fn invokes_onnx_override_hook_on_low_confidence() {
        let clf = IntentClassifier::with_threshold(0.8);
        let embedder = HashEmbeddingProvider::default();
        let hook =
            |_prompt: &str, _emb: &dyn EmbeddingProvider| Some((PromptIntent::Browser, 0.92));

        let result = clf.classify_with_override("hello there", Some(&embedder), Some(&hook));
        assert_eq!(result.intent, PromptIntent::Browser);
        assert_eq!(result.source, ClassificationSource::Layer2Onnx);
        assert!((result.confidence - 0.92).abs() < 1e-5);
    }
}
