use clap::{Parser, Subcommand};
use rbox_fleet::{Allocate, Fleet};

#[derive(Parser)]
#[command(name = "rbox", version, about = "Coordinator-only Rex fleet commands")]
enum Coordinator {
    Fleet(Fleet),
    Worker {
        #[command(subcommand)]
        action: Worker,
    },
}
#[derive(Subcommand)]
enum Worker {
    Create(Allocate),
}

fn main() -> anyhow::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--rbox-task") {
        return rbox_fleet::run_payload(
            &std::env::args()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing task"))?,
        );
    }

    // A coordinator may expose the same CLI via a symlink without installing cloud tooling.
    if std::env::args_os()
        .next()
        .is_some_and(|p| std::path::Path::new(&p).ends_with("rbox"))
    {
        match Coordinator::parse() {
            Coordinator::Fleet(f) => rbox_fleet::execute(f),
            Coordinator::Worker {
                action: Worker::Create(a),
            } => rbox_fleet::create_worker(a),
        }
    } else {
        rbox_fleet::execute(Fleet::parse())
    }
}
