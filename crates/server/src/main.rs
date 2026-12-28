use std::process::ExitCode;

fn main() -> ExitCode {
    mail_server::run(std::env::args_os().skip(1))
}
