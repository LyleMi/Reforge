fn main() -> std::process::ExitCode {
    match reforge::run_from(std::env::args_os()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => error.report_and_exit_code(),
    }
}
