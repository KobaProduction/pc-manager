use syn::visit::{self, Visit};
use syn::{BinOp, Block, Expr, FnArg, Signature, Type};

pub const FILE_LINES: usize = 500;

pub struct Metric(pub &'static str, pub usize, pub usize);

pub fn measure(sig: &Signature, block: &Block) -> [Metric; 6] {
    let mut flow = Flow::default();
    flow.visit_block(block);
    let span = block.brace_token.span;
    let lines = span.close().end().line - span.open().start().line + 1;
    let bools = sig.inputs.iter().filter(|arg| is_bool(arg)).count();
    [
        Metric("body lines", lines, 20),
        Metric("branch score", flow.score, 15),
        Metric("nesting", flow.deepest, 3),
        Metric("inputs", sig.inputs.len(), 5),
        Metric("bool inputs", bools, 1),
        Metric("cyclomatic complexity", 1 + flow.decisions, 10),
    ]
}

fn is_bool(arg: &FnArg) -> bool {
    let FnArg::Typed(param) = arg else {
        return false;
    };
    let Type::Path(path) = param.ty.as_ref() else {
        return false;
    };
    path.path.is_ident("bool")
}

#[derive(Default)]
struct Flow {
    depth: usize,
    deepest: usize,
    score: usize,
    decisions: usize,
}

impl Flow {
    // Match alternatives add paths, while nesting adds weight to the structural score.
    fn nested(&mut self, expr: &Expr, paths: usize) {
        self.decisions += paths;
        self.depth += 1;
        self.deepest = self.deepest.max(self.depth);
        self.score += self.depth;
        visit::visit_expr(self, expr);
        self.depth -= 1;
    }

    fn extra_condition(&mut self) {
        self.decisions += 1;
        self.score += 1;
    }
}

impl<'ast> Visit<'ast> for Flow {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        match expr {
            Expr::If(_) | Expr::ForLoop(_) | Expr::While(_) => self.nested(expr, 1),
            Expr::Loop(_) => self.nested(expr, 0),
            Expr::Match(m) => self.nested(expr, m.arms.len().saturating_sub(1)),
            _ => {
                self.count_decisions(expr);
                visit::visit_expr(self, expr);
            }
        }
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if local
            .init
            .as_ref()
            .is_some_and(|init| init.diverge.is_some())
        {
            self.decisions += 1;
        }
        visit::visit_local(self, local);
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        if arm.guard.is_some() {
            self.extra_condition();
        }
        visit::visit_arm(self, arm);
    }
}

impl Flow {
    fn count_decisions(&mut self, expr: &Expr) {
        match expr {
            Expr::Binary(b) if matches!(b.op, BinOp::And(_) | BinOp::Or(_)) => {
                self.extra_condition();
            }
            Expr::Try(_) => self.decisions += 1,
            _ => {}
        }
    }
}
