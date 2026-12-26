mod metrics;

use metrics::{FILE_LINES, Metric, measure};
use std::io::{self, Read};
use std::{fs, process::ExitCode};
use syn::visit::{self, Visit};
use syn::{Block, Signature};

#[derive(Default)]
struct Report {
    functions: usize,
    failed: usize,
    oversized: usize,
    diagnostics: Vec<String>,
}

struct Inspector<'a> {
    path: &'a str,
    report: &'a mut Report,
}

impl Inspector<'_> {
    fn function(&mut self, sig: &Signature, block: &Block) {
        let start = block.brace_token.span.open().start().line;
        let before = self.report.diagnostics.len();
        self.report.functions += 1;
        for Metric(label, actual, limit) in measure(sig, block) {
            if actual > limit {
                self.report.diagnostics.push(format!(
                    "{}:{start}: {}: {label} {actual} > {limit}",
                    self.path, sig.ident
                ));
            }
        }
        self.report.failed += usize::from(self.report.diagnostics.len() != before);
    }
}

impl<'ast> Visit<'ast> for Inspector<'_> {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.function(&item.sig, &item.block);
        visit::visit_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.function(&item.sig, &item.block);
        visit::visit_impl_item_fn(self, item);
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if let Some(block) = &item.default {
            self.function(&item.sig, block);
        }
        visit::visit_trait_item_fn(self, item);
    }
}

impl Report {
    fn inspect(&mut self, path: &str, source: &str) -> syn::Result<()> {
        let lines = source.lines().count();
        if lines > FILE_LINES {
            self.oversized += 1;
            self.diagnostics
                .push(format!("{path}: file lines {lines} > {FILE_LINES}"));
        }
        let file = syn::parse_file(source)?;
        Inspector { path, report: self }.visit_file(&file);
        Ok(())
    }

    fn finish(self) -> ExitCode {
        for message in &self.diagnostics {
            eprintln!("{message}");
        }
        eprintln!(
            "Rust structure: {}/{} functions over budget, {} oversized files",
            self.failed, self.functions, self.oversized
        );
        if self.diagnostics.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

fn main() -> io::Result<ExitCode> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    if input.is_empty() {
        return Err(io::Error::other("no Rust files supplied"));
    }
    let mut report = Report::default();
    for path in input.split_terminator('\0') {
        let source = fs::read_to_string(path)
            .map_err(|error| io::Error::other(format!("{path}: {error}")))?;
        report
            .inspect(path, &source)
            .map_err(|error| io::Error::other(format!("{path}: {error}")))?;
    }
    Ok(report.finish())
}

#[cfg(test)]
mod tests;
