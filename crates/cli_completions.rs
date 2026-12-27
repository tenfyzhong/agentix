//! Shell completion generation shared by the Agentix and Taskix binaries.

pub fn generate(shell: clap_complete::Shell, mut command: clap::Command) {
    let name = env!("CARGO_PKG_NAME");
    clap_complete::generate(shell, &mut command, name, &mut std::io::stdout());

    // clap_complete's Fish generator skips positional arguments. Use the CLI's
    // accepted targets so adding a new integration also updates completion.
    if shell == clap_complete::Shell::Fish
        && let Some(target) = command
            .find_subcommand("setup")
            .and_then(|setup| setup.get_positionals().next())
    {
        let values = target.get_possible_values();
        let targets = values
            .iter()
            .map(clap::builder::PossibleValue::get_name)
            .collect::<Vec<_>>()
            .join(" ");
        println!(
            r#"complete -c {name} -n "__fish_{name}_using_subcommand setup; and not __fish_seen_subcommand_from {targets}" -f -a "{targets}""#
        );
    }
}
