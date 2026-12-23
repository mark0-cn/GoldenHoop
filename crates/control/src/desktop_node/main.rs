//! Socket-activated KVM-node adapter. One request per connection, no
//! cluster credentials, TCP listeners or caller-supplied command lines.
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
fn main() {
    if service::run().is_err() {
        std::process::exit(1)
    }
}
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The desktop node adapter requires Linux.");
    std::process::exit(1)
}
