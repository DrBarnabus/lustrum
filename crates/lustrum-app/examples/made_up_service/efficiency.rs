//! The made-up numbers of Efficiency.

use lustrum_model::{
    Avoidable, BucketSize, Compactions, Efficiency, Finding, FirstOf, NamedSession, Rule, RuleFindings, SessionDetail,
};

/// As if there were only this session.
pub fn efficiency(session: &SessionDetail) -> Efficiency {
    let summary = &session.summary;
    let findings = &session.findings.first;
    let is_named = |tool: &str| findings.iter().any(|finding| finding.evidence.tool() == Some(tool));
    let tools = session.tools.iter().map(|row| &row.tool);
    let mut tools: Vec<_> = tools.filter(|tool| is_named(&tool.name)).cloned().collect();
    tools.sort_by(|one, other| one.name.cmp(&other.name));
    Efficiency {
        period: None,
        bucket_size: BucketSize::Day,
        buckets: Vec::new(),
        compactions: Compactions::default(),
        by_rule: Rule::ALL.iter().map(|&rule| of_rule(rule, findings)).collect(),
        sessions_with_findings: u64::from(!findings.is_empty()),
        tools,
        sessions: vec![NamedSession {
            session: summary.session.clone(),
            title: summary.title.clone(),
            project: summary.project.clone(),
            subagents: Vec::new(),
        }],
    }
}

fn of_rule(rule: Rule, findings: &[Finding]) -> RuleFindings {
    let found = findings.iter().filter(|finding| finding.evidence.rule() == rule);
    let found: Vec<_> = found.cloned().collect();
    let costs = found.iter().map(|finding| finding.avoidable_nanodollars);
    let avoidable = Avoidable {
        nanodollars: costs.clone().flatten().sum(),
        unpriced_findings: costs.filter(Option::is_none).count() as u64,
    };
    RuleFindings {
        rule,
        sessions: u64::from(!found.is_empty()),
        findings: FirstOf::new(found.into_iter()),
        avoidable: rule.has_cost().then_some(avoidable),
    }
}
