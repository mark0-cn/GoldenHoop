//! Compile GoldenHoop network policies and evaluate candidate destinations.
//!
//! Start with the service's [`NetworkPolicy`]. Compile each user policy with
//! [`Policy::compile`], then give those layers and the operator's [`Overlays`]
//! to a [`Model`]. A [`Decision`] explains which rule or default applied.
//! Installing the policy and enforcing it on traffic are the runtime's responsibility.
//!
//! # Evaluate an address
//!
//! This policy allows TCP port 443 in one subnet. The same port on UDP still
//! follows the default deny rule.
//!
//! ```
//! use goldenhoop_policy::{Model, Overlays, Packet, Policy, Transport};
//! use goldenhoop_protocol::{NetworkAction, NetworkPolicy, NetworkRule};
//! use std::net::IpAddr;
//!
//! let policy = Policy::compile(&NetworkPolicy {
//!     default_action: NetworkAction::Deny,
//!     rules: vec![NetworkRule {
//!         destination: "192.0.2.0/24".into(),
//!         ports: vec![443],
//!         action: NetworkAction::Allow,
//!     }],
//! })?;
//! let model = Model::new(vec![policy], Overlays::default())?;
//! let address = IpAddr::from([192, 0, 2, 7]);
//! let tcp = Packet::new(address, Transport::Tcp, Some(443))?;
//! let udp = Packet::new(address, Transport::Udp, Some(443))?;
//! assert_eq!(model.address_candidate(&tcp).action, NetworkAction::Allow);
//! assert_eq!(model.address_candidate(&udp).action, NetworkAction::Deny);
//! # Ok::<(), goldenhoop_protocol::ApiError>(())
//! ```
//!
//! Use [`Model::dns_candidate`] to evaluate a name before resolution. An
//! allowed name alone does not authorize a connection to an IP address.
use goldenhoop_protocol::{ApiError, ErrorCode, NetworkAction, NetworkPolicy};
use ipnet::IpNet;
use std::{collections::BTreeSet, net::IpAddr};

/// Maximum rules in one user policy or one operator allow or deny list.
pub const MAX_RULES: usize = 256;
/// Maximum submitted port entries in one rule, counted before deduplication.
pub const MAX_PORTS_PER_RULE: usize = 256;
const MAX_TARGET_BYTES: usize = 1024;

mod decision;
pub use decision::{Decision, DecisionOrigin, Model, Overlays, Packet, Transport};

fn invalid(message: &'static str) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, message)
}

/// A canonical ASCII DNS name, suitable for equality and label-boundary comparisons.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Domain(String);

impl Domain {
    /// Normalize a DNS name using IDNA and remove an optional trailing root dot.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] for invalid labels, names outside
    /// the length limits, or a final label that could be parsed as a numeric address.
    pub fn parse(value: &str) -> Result<Self, ApiError> {
        if value.is_empty()
            || value.len() > MAX_TARGET_BYTES
            || value
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(invalid("invalid network domain length"));
        }
        // UTS46 mapping plus explicit DNS/LDH bounds. Hyphens in positions 3/4
        // remain valid for real CDN/GitHub names; underscores and URI syntax do
        // not become hostnames. A single canonical root dot is permitted.
        let ascii = idna::domain_to_ascii_cow(value.as_bytes(), idna::AsciiDenyList::STD3)
            .map_err(|_| invalid("invalid network domain"))?;
        let ascii = ascii.strip_suffix('.').unwrap_or(&ascii);
        if ascii.is_empty() || ascii.len() > 253 {
            return Err(invalid("invalid network domain length"));
        }
        for label in ascii.split('.') {
            if label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            {
                return Err(invalid("invalid network domain label"));
            }
        }
        let last = ascii.rsplit('.').next().expect("nonempty domain");
        // URL/libc resolvers can interpret shortened, integer, hexadecimal or
        // zero-prefixed numeric hosts as IPv4. They must never fall through to
        // a name rule and evade an address restriction.
        if last.bytes().all(|byte| byte.is_ascii_digit())
            || last
                .strip_prefix("0x")
                .is_some_and(|hex| hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return Err(invalid("numeric address syntax is not a network domain"));
        }
        Ok(Self(ascii.to_owned()))
    }

    /// Borrow the canonical spelling, without a trailing root dot.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Return whether this name is a strict descendant of `base` at a DNS label boundary.
    /// A name compares false against itself.
    pub fn is_subdomain_of(&self, base: &Self) -> bool {
        self.0
            .strip_suffix(&base.0)
            .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.'))
    }
}

/// A parsed destination expression used by a [`Rule`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// The `*` target, matching names or addresses subject to the rule's port restriction.
    Any,
    Address(IpAddr),
    Network(IpNet),
    /// Only the exact canonical DNS name.
    Domain(Domain),
    /// Descendants of the base domain (`*.example.org` excludes `example.org`).
    Subdomains(Domain),
}

impl Destination {
    /// Parse a wildcard, DNS name, IP address, or network prefix from a policy.
    /// IPv4-mapped IPv6 addresses and mapped network prefixes are normalized to IPv4.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] for an invalid target, including
    /// CIDRs with host bits set or names rejected by [`Domain::parse`].
    pub fn parse(value: &str) -> Result<Self, ApiError> {
        if value.is_empty()
            || value.len() > MAX_TARGET_BYTES
            || value
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(invalid("invalid network target"));
        }
        if value == "*" {
            return Ok(Self::Any);
        }
        if let Some(base) = value.strip_prefix("*.") {
            return Ok(Self::Subdomains(Domain::parse(base)?));
        }
        if value.contains('/') {
            let network: IpNet = value.parse().map_err(|_| invalid("invalid network CIDR"))?;
            if network.addr() != network.network() {
                return Err(invalid("network CIDR contains host bits"));
            }
            let network = match network {
                IpNet::V6(ipv6) if ipv6.addr().to_ipv4_mapped().is_some() => {
                    let prefix = ipv6
                        .prefix_len()
                        .checked_sub(96)
                        .ok_or_else(|| invalid("ambiguous IPv4-mapped network prefix"))?;
                    IpNet::new(
                        IpAddr::V4(ipv6.addr().to_ipv4_mapped().expect("mapped address")),
                        prefix,
                    )
                    .map_err(|_| invalid("invalid IPv4-mapped network prefix"))?
                }
                network => network,
            };
            return Ok(Self::Network(network));
        }
        let without_root_dot = value.strip_suffix('.').unwrap_or(value);
        if let Ok(address) = without_root_dot.parse::<IpAddr>() {
            return Ok(Self::Address(address.to_canonical()));
        }
        Ok(Self::Domain(Domain::parse(value)?))
    }
}

/// A compiled destination, port restriction and action in the input rule order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    destination: Destination,
    ports: BTreeSet<u16>,
    action: NetworkAction,
}

impl Rule {
    pub fn destination(&self) -> &Destination {
        &self.destination
    }
    /// Return the destination ports that qualify this rule, in sorted order. A nonempty set matches
    /// only TCP on these destination ports. An empty set imposes no transport restriction.
    pub fn ports(&self) -> &BTreeSet<u16> {
        &self.ports
    }
    pub fn action(&self) -> NetworkAction {
        self.action
    }
}

/// A validated user policy layer. Use [`Model`] to evaluate it with its ancestors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    default_action: NetworkAction,
    rules: Vec<Rule>,
}

impl Policy {
    /// Validate every rule and canonicalize its target and port set.
    /// Nonempty port lists are valid only with IP, CIDR, or `*` targets.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::QuotaExceeded`] for more than [`MAX_RULES`] rules
    /// or [`MAX_PORTS_PER_RULE`] port entries per rule. Invalid targets,
    /// port zero, and port-qualified domain rules return [`ErrorCode::InvalidRequest`].
    pub fn compile(value: &NetworkPolicy) -> Result<Self, ApiError> {
        if value.rules.len() > MAX_RULES {
            return Err(ApiError::new(
                ErrorCode::QuotaExceeded,
                "too many network rules",
            ));
        }
        let mut rules = Vec::with_capacity(value.rules.len());
        for rule in &value.rules {
            if rule.ports.len() > MAX_PORTS_PER_RULE {
                return Err(ApiError::new(
                    ErrorCode::QuotaExceeded,
                    "too many network rule ports",
                ));
            }
            if rule.ports.contains(&0) {
                return Err(invalid("network port zero is invalid"));
            }
            let destination = Destination::parse(&rule.destination)?;
            if !rule.ports.is_empty()
                && matches!(
                    destination,
                    Destination::Domain(_) | Destination::Subdomains(_)
                )
            {
                return Err(invalid(
                    "network ports qualify only IP, CIDR or wildcard targets",
                ));
            }
            rules.push(Rule {
                destination,
                ports: rule.ports.iter().copied().collect(),
                action: rule.action,
            });
        }
        Ok(Self {
            default_action: value.default_action,
            rules,
        })
    }

    /// Return the action for a candidate with no matching rule in this layer.
    pub fn default_action(&self) -> NetworkAction {
        self.default_action
    }
    /// Borrow the rules in the order used for [`DecisionOrigin`] indices.
    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }
}
