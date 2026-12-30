use ccusage_adapter_common::source::{EntryDescriptor, EntrySource, LoadContext};
use ccusage_core::{
    Diagnostics, LoadedEntry, Result, Skip, SkipKind, TimestampMs, TokenUsageRaw, cli,
    cli::AgentCommandArgs, date_at, parse_ts_timestamp,
};

mod loader;
mod parser;
mod paths;
mod report;

pub struct Andorra;
pub static SOURCE: Andorra = Andorra;

impl EntrySource for Andorra {
    fn descriptor(&self) -> EntryDescriptor {
        EntryDescriptor {
            table: ccusage_adapter_common::source::TableStyle::AutoCacheCreation,
            ..EntryDescriptor::standard("andorra", "Andorra Code")
        }
    }

    fn load_entries(&self, cx: &LoadContext<'_>) -> Result<Vec<LoadedEntry>> {
        loader::load_entries(cx)
    }
}

pub fn run(args: AgentCommandArgs) -> Result<()> {
    report::run_focused(args)
}
