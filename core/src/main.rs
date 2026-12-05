mod app;
mod cmd;
mod config;
mod db;
mod features;
mod helper;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    cmd::run().await
}
