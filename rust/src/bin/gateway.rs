//! `moonmobile-gateway`: MoonMobile's engine on the station's server (see `src/gateway`).

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(moonmobile::gateway::server::main(&args));
}
