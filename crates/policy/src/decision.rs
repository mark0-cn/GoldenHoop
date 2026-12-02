//! Candidate decisions only. DNS answers, leased grants, kernel installation,
//! credentials and capability publication require independent trusted checks.
use super::*;
use goldenhoop_protocol::NetworkRule;

/// Transport of a candidate packet, used to interpret its destination port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Tcp,
    Udp,
    Other,
}

/// The destination address and transport metadata needed for a policy decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    address: IpAddr,
    transport: Transport,
    port: Option<u16>,
}

impl Packet {
    /// Construct a candidate, normalizing an IPv4-mapped address to IPv4.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] unless TCP or UDP has a nonzero
    /// destination port, or [`Transport::Other`] has no port.
    pub fn new(address: IpAddr, transport: Transport, port: Option<u16>) -> Result<Self, ApiError> {
        if matches!(transport, Transport::Tcp | Transport::Udp) != port.is_some() || port == Some(0)
        {
            return Err(invalid("invalid candidate transport or port"));
        }
        Ok(Self {
            address: address.to_canonical(),
            transport,
            port,
        })
    }
    /// Return the canonical destination address.
    pub fn address(&self) -> IpAddr {
        self.address
    }
    pub fn transport(&self) -> Transport {
        self.transport
    }
    pub fn port(&self) -> Option<u16> {
        self.port
    }
}

/// Identifies the layer and rule responsible for a decision. Indices are zero-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionOrigin {
    /// The TCP destination port was outside the operator's permitted port set.
    PortFloor,
    /// An operator deny rule matched, at the given index in the deny list.
    DenyAlways(usize),
    /// An operator allow rule matched, at the given index in the allow list.
    AllowAlways(usize),
    /// A user layer refused the candidate.
    UserDeny {
        /// Position of the layer in the policy vector passed to [`Model::new`].
        level: usize,
        /// Matching deny rule index, or `None` if the layer's default denied the candidate.
        rule: Option<usize>,
    },
    /// Every user layer allowed the candidate and no operator override decided it.
    UserAgreement,
}

/// A candidate action and the rule or default that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub action: NetworkAction,
    pub origin: DecisionOrigin,
}

/// Operator-owned rules evaluated before user policies. The default has no overrides.
#[derive(Debug, Clone, Default)]
pub struct Overlays {
    deny: Vec<Rule>,
    allow: Vec<Rule>,
    tcp_cap: Option<BTreeSet<u16>>,
}

impl Overlays {
    /// Compile the operator deny and allow lists and an optional set of permitted TCP ports.
    /// A missing or empty port set leaves TCP unrestricted by this overlay.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::QuotaExceeded`] for oversized lists or entries.
    /// Invalid rules, a rule whose action disagrees with its list, or port zero
    /// in the operator port set return [`ErrorCode::InvalidRequest`].
    pub fn compile(
        deny: &[NetworkRule],
        allow: &[NetworkRule],
        tcp_cap: Option<&[u16]>,
    ) -> Result<Self, ApiError> {
        fn compile_list(
            rules: &[NetworkRule],
            action: NetworkAction,
        ) -> Result<Vec<Rule>, ApiError> {
            if rules.len() > MAX_RULES {
                return Err(ApiError::new(
                    ErrorCode::QuotaExceeded,
                    "too many operator network rules",
                ));
            }
            for rule in rules {
                if rule.action != action {
                    return Err(invalid("operator overlay action does not match its role"));
                }
                if rule.destination.len() > MAX_TARGET_BYTES
                    || rule.ports.len() > MAX_PORTS_PER_RULE
                {
                    return Err(ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "operator network rule exceeds limits",
                    ));
                }
            }
            Ok(Policy::compile(&NetworkPolicy {
                default_action: NetworkAction::Deny,
                rules: rules.to_vec(),
            })?
            .rules)
        }
        let tcp_cap = match tcp_cap.filter(|ports| !ports.is_empty()) {
            Some(ports) => {
                if ports.len() > 65535 {
                    return Err(ApiError::new(
                        ErrorCode::QuotaExceeded,
                        "operator port cap exceeds limits",
                    ));
                }
                if ports.contains(&0) {
                    return Err(invalid("operator port cap contains port zero"));
                }
                Some(ports.iter().copied().collect())
            }
            None => None,
        };
        Ok(Self {
            deny: compile_list(deny, NetworkAction::Deny)?,
            allow: compile_list(allow, NetworkAction::Allow)?,
            tcp_cap,
        })
    }
}

/// A bounded hierarchy of user policy layers, plus higher-authority overlays.
/// An allow decision is a proposal, never an installed or usable network grant.
pub struct Model {
    policies: Vec<Policy>,
    overlays: Overlays,
}

impl Model {
    /// Combine one to five compiled user layers in the order supplied.
    /// An operator port restriction takes precedence over deny and allow lists.
    /// Without an operator override, a deny from any user layer wins.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] if the number of layers is outside this range.
    pub fn new(policies: Vec<Policy>, overlays: Overlays) -> Result<Self, ApiError> {
        if policies.is_empty() || policies.len() > 5 {
            return Err(invalid(
                "network policy hierarchy must contain one to five levels",
            ));
        }
        Ok(Self { policies, overlays })
    }

    /// Evaluate a canonical DNS name against wildcard and domain rules before resolution.
    pub fn dns_candidate(&self, name: &Domain) -> Decision {
        self.decide(|rule| rule.matches_name(name), None)
    }

    /// Evaluate a destination using its address and transport, without a DNS grant.
    pub fn address_candidate(&self, packet: &Packet) -> Decision {
        self.decide_address(packet, None)
    }

    fn decide_address(&self, packet: &Packet, source: Option<DecisionOrigin>) -> Decision {
        if packet.transport == Transport::Tcp
            && self
                .overlays
                .tcp_cap
                .as_ref()
                .is_some_and(|cap| !cap.contains(&packet.port.expect("validated TCP port")))
        {
            return Decision {
                action: NetworkAction::Deny,
                origin: DecisionOrigin::PortFloor,
            };
        }
        self.decide(|rule| rule.matches_address(packet), source)
    }

    /// Evaluate an address using the origin of a separately authenticated DNS grant.
    /// The caller must verify the grant applies to this address and is still valid.
    /// The TCP port restriction and operator address rules still take precedence.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorCode::InvalidRequest`] unless `source` is
    /// [`DecisionOrigin::UserAgreement`] or [`DecisionOrigin::AllowAlways`].
    pub fn leased_address_candidate(
        &self,
        packet: &Packet,
        source: DecisionOrigin,
    ) -> Result<Decision, ApiError> {
        if !matches!(
            source,
            DecisionOrigin::UserAgreement | DecisionOrigin::AllowAlways(_)
        ) {
            return Err(invalid("DNS source has no grant authority"));
        }
        Ok(self.decide_address(packet, Some(source)))
    }

    fn decide(&self, matches: impl Fn(&Rule) -> bool, source: Option<DecisionOrigin>) -> Decision {
        if let Some(index) = self.overlays.deny.iter().position(&matches) {
            return Decision {
                action: NetworkAction::Deny,
                origin: DecisionOrigin::DenyAlways(index),
            };
        }
        if let Some(index) = self.overlays.allow.iter().position(&matches) {
            return Decision {
                action: NetworkAction::Allow,
                origin: DecisionOrigin::AllowAlways(index),
            };
        }
        if let Some(origin @ DecisionOrigin::AllowAlways(_)) = source {
            return Decision {
                action: NetworkAction::Allow,
                origin,
            };
        }
        for (level, policy) in self.policies.iter().enumerate() {
            let mut allowed = source == Some(DecisionOrigin::UserAgreement);
            for (index, rule) in policy
                .rules
                .iter()
                .enumerate()
                .filter(|(_, rule)| matches(rule))
            {
                if rule.action == NetworkAction::Deny {
                    return Decision {
                        action: NetworkAction::Deny,
                        origin: DecisionOrigin::UserDeny {
                            level,
                            rule: Some(index),
                        },
                    };
                }
                allowed = true;
            }
            if !allowed && policy.default_action == NetworkAction::Deny {
                return Decision {
                    action: NetworkAction::Deny,
                    origin: DecisionOrigin::UserDeny { level, rule: None },
                };
            }
        }
        Decision {
            action: NetworkAction::Allow,
            origin: DecisionOrigin::UserAgreement,
        }
    }
}

impl Rule {
    fn matches_name(&self, name: &Domain) -> bool {
        if !self.ports.is_empty() {
            return false;
        }
        match &self.destination {
            Destination::Any => true,
            Destination::Domain(domain) => domain == name,
            Destination::Subdomains(base) => name.is_subdomain_of(base),
            Destination::Address(_) | Destination::Network(_) => false,
        }
    }

    fn matches_address(&self, packet: &Packet) -> bool {
        if !self.ports.is_empty()
            && (packet.transport != Transport::Tcp
                || !self
                    .ports
                    .contains(&packet.port.expect("validated TCP port")))
        {
            return false;
        }
        match &self.destination {
            Destination::Any => true,
            Destination::Address(address) => *address == packet.address,
            Destination::Network(network) => network.contains(&packet.address),
            // A name rule is not an address permission. The real data plane
            // must validate and install a bounded DNS-source lease separately.
            Destination::Domain(_) | Destination::Subdomains(_) => false,
        }
    }
}
