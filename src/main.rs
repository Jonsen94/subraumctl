use clap::Parser;
use subraumctl::cli::Cli;

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    // `subraumctl … | head` closes stdout early. println! panics on that;
    // exit quietly like other command line tools instead.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let broken_pipe = info
            .payload_as_str()
            .is_some_and(|message| message.starts_with("failed printing to std"));
        if broken_pipe {
            std::process::exit(141);
        }
        default_hook(info);
    }));
    let cli = Cli::parse();
    subraumctl::commands::run(cli).await?;
    Ok(())
}
