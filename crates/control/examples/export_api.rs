fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", goldenhoop_control::api::openapi().to_pretty_json()?);
    Ok(())
}
