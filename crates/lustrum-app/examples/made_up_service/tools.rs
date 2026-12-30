//! The made-up numbers of Tools.

use lustrum_model::{SessionDetail, ToolReport, ToolRow, ToolTotals};

/// As if there were only this session.
pub fn report(session: &SessionDetail) -> ToolReport {
    let rows = session.tools.clone();
    let sum = |amount: fn(&ToolRow) -> u64| rows.iter().map(amount).sum();
    ToolReport {
        period: None,
        total: ToolTotals {
            calls: sum(|row| row.totals.calls),
            succeeded: sum(|row| row.totals.succeeded),
            failed: sum(|row| row.totals.failed),
            ..ToolTotals::ZERO
        },
        rows,
    }
}
