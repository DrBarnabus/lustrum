//! The made-up numbers of Efficiency.

use lustrum_model::{BucketSize, Efficiency, NamedSession, SessionDetail};

/// As if there were only this session.
pub fn efficiency(session: &SessionDetail) -> Efficiency {
    let summary = &session.summary;
    Efficiency {
        period: None,
        bucket_size: BucketSize::Day,
        buckets: Vec::new(),
        findings: session.findings.clone(),
        sessions: vec![NamedSession {
            session: summary.session.clone(),
            title: summary.title.clone(),
            project: summary.project.clone(),
            subagents: Vec::new(),
        }],
    }
}
