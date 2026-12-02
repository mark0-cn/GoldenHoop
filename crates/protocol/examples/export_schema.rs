fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("{}", goldenhoop_protocol::domain_schema().to_pretty_json()?);
    Ok(())
}
