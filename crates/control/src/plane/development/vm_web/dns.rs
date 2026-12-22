//! A private synthetic DNS server. A records point only to the in-cluster
//! gateway. No guest DNS packets or arbitrary record names are forwarded.
use super::*;
use tokio::net::UdpSocket;

const MAX: usize = 1232;

fn reply(query: &[u8], address: Ipv4Addr) -> Option<Vec<u8>> {
    if query.len() < 17
        || query.len() > MAX
        || query[2] & 0xfe != 0
        || query[3] & 0xcf != 0
        || query[4..10] != [0, 1, 0, 0, 0, 0]
        || query[10] != 0
        || query[11] > 1
    {
        return None;
    }
    let mut offset = 12;
    let mut labels = Vec::new();
    loop {
        let len = *query.get(offset)? as usize;
        offset += 1;
        if len == 0 {
            break;
        }
        if len > 63 {
            return None;
        }
        let label = std::str::from_utf8(query.get(offset..offset + len)?).ok()?;
        if label.contains('.') {
            return None;
        }
        labels.push(label);
        offset += len;
        if offset > 266 {
            return None;
        }
    }
    let question = query.get(offset..offset + 4)?;
    let end = offset + 4;
    if query[11] == 0 {
        if query.len() != end {
            return None;
        }
    } else {
        // Ignore EDNS options, never echo additional data or client subnets.
        let extra = query.get(end..)?;
        if extra.len() < 11
            || extra[..3] != [0, 0, 41]
            || extra.len() != 11 + usize::from(u16::from_be_bytes([extra[9], extra[10]]))
        {
            return None;
        }
    }
    let name = labels.join(".").to_ascii_lowercase();
    let valid = name == CHECK_HOST || policy::domain(&name).is_ok();
    let answer = valid && question == [0, 1, 0, 1];
    let mut result = query[..end].to_vec();
    result[2] = 0x80 | (query[2] & 1);
    result[3] = if valid { 0x80 } else { 0x83 };
    result[7] = u8::from(answer);
    result[11] = 0;
    if answer {
        // Name checks happen on each HTTP Host / TLS SNI, including cached
        // resolutions, so a changed allowlist takes effect without a DNS flush.
        result.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 15, 0, 4]);
        result.extend_from_slice(&address.octets());
    }
    Some(result)
}

pub(super) async fn tcp(stream: &mut TcpStream, ip: Ipv4Addr) -> io::Result<()> {
    let len = usize::from(stream.read_u16().await?);
    if len > MAX {
        return Err(denied());
    }
    let mut q = vec![0; len];
    stream.read_exact(&mut q).await?;
    let answer = reply(&q, ip).ok_or_else(denied)?;
    stream.write_u16(answer.len() as u16).await?;
    stream.write_all(&answer).await
}

pub(super) async fn serve(socket: UdpSocket, address: Ipv4Addr, config: Weak<Config>) {
    let mut packet = [0; MAX + 1];
    loop {
        let Ok((n, peer)) = socket.recv_from(&mut packet).await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        if config.strong_count() == 0 {
            break;
        }
        if let Some(answer) = reply(&packet[..n], address) {
            let _ = socket.send_to(&answer, peer).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limited_dns_only_returns_its_own_ipv4_address() {
        let ip = Ipv4Addr::new(10, 43, 80, 9);
        let mut q=b"\xab\xcd\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01".to_vec();
        let a = reply(&q, ip).unwrap();
        assert_eq!(&a[..8], b"\xab\xcd\x81\x80\x00\x01\x00\x01");
        assert!(a.ends_with(&ip.octets()));
        for i in 0..q.len() {
            assert!(reply(&q[..i], ip).is_none())
        }
        q[26] = 28;
        assert_eq!(reply(&q, ip).unwrap()[7], 0);
        q[26] = 1;
        q[11] = 1;
        q.extend_from_slice(&[0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0]);
        assert_eq!(reply(&q, ip).unwrap(), a);
        q[12] = 192;
        assert!(reply(&q, ip).is_none());
    }
}
