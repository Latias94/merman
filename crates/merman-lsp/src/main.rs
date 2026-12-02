use merman_lsp::{MermanLanguageServer, StdioTermination, serve_stdio};
use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|argument| argument == "--version" || argument == "-V")
    {
        println!("merman-lsp {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    run_server()
}

#[tokio::main]
async fn run_server() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let (service, socket) = MermanLanguageServer::service();
    termination_exit_code(serve_stdio(stdin, stdout, socket, service).await)
}

fn termination_exit_code(termination: StdioTermination) -> ExitCode {
    match termination {
        StdioTermination::ExitWithoutShutdown
        | StdioTermination::InputOverloaded
        | StdioTermination::OutputClosed => ExitCode::FAILURE,
        StdioTermination::InputClosed | StdioTermination::ExitAfterShutdown => ExitCode::SUCCESS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_overload_maps_to_process_failure() {
        assert_eq!(
            termination_exit_code(StdioTermination::InputOverloaded),
            ExitCode::FAILURE
        );
    }
}
