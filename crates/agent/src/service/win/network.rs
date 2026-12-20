//! Expose only private loopback listeners owned by the guest's tracked Jobs.
//! Port 31809 pairs the existing authenticated policy relay with HTTP clients.
use super::*;
use std::{
    os::windows::io::{FromRawHandle, OwnedHandle},
    sync::{LazyLock, Mutex as Guard, Weak},
};
use tokio::net::TcpListener;
use windows_sys::Win32::{
    NetworkManagement::IpHelper::*,
    System::{
        JobObjects::IsProcessInJob,
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};
static JOBS: LazyLock<Guard<Vec<Weak<OwnedHandle>>>> = LazyLock::new(Default::default);
pub(super) fn track(job: &Arc<OwnedHandle>) {
    if let Ok(mut list) = JOBS.lock() {
        list.retain(|j| j.strong_count() != 0);
        list.push(Arc::downgrade(job))
    }
}
fn owns(pid: u32) -> bool {
    let Ok(allowed) = JOBS.lock() else {
        return false;
    };
    // SAFETY: only query access is requested. A successful process handle
    // becomes owned exactly once and each upgraded Job Arc pins its handle.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return false;
        }
        let proc = OwnedHandle::from_raw_handle(p);
        allowed.iter().filter_map(Weak::upgrade).any(|job| {
            let mut yes = 0;
            IsProcessInJob(proc.as_raw_handle(), job.as_raw_handle(), &mut yes) != 0 && yes != 0
        })
    }
}
pub(in crate::service) fn ports() -> Result<Vec<u16>, ApiError> {
    let mut bytes = 0u32;
    let mut result = vec![31809];
    // SAFETY: the size query precedes allocation. MIB_TCPROW_OWNER_PID is
    // DWORD aligned. Reject a table larger than our live buffer before access.
    unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut bytes,
            0,
            2,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        );
        if !(4..=4 * 1024 * 1024).contains(&bytes) {
            return Ok(result);
        }
        let mut buf = vec![0u32; (bytes as usize).div_ceil(4)];
        if GetExtendedTcpTable(
            buf.as_mut_ptr().cast(),
            &mut bytes,
            0,
            2,
            TCP_TABLE_OWNER_PID_LISTENER,
            0,
        ) != 0
        {
            return Ok(result);
        }
        let count = buf[0] as usize;
        if count > (buf.len() - 1) * 4 / size_of::<MIB_TCPROW_OWNER_PID>() {
            return Ok(result);
        }
        for row in
            std::slice::from_raw_parts(buf.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(), count)
        {
            let port = u16::from_be(row.dwLocalPort as u16);
            if matches!(row.dwLocalAddr, 0 | 0x0100007f)
                && port >= 1024
                && !matches!(port, 31808 | 31809 | 5900)
                && owns(row.dwOwningPid)
            {
                result.push(port)
            }
        }
    }
    result.sort_unstable();
    result.dedup();
    Ok(result)
}
pub(super) async fn start() -> io::Result<()> {
    let clients = TcpListener::bind(("127.0.0.1", 31808)).await?;
    let relays = TcpListener::bind(("127.0.0.1", 31809)).await?;
    tokio::spawn(async move {
        let capacity = Arc::new(Semaphore::new(10));
        while let Ok((mut relay, _)) = relays.accept().await {
            let Ok(slot) = capacity.clone().acquire_owned().await else {
                break;
            };
            let mut byte = [0u8; 1];
            tokio::select! {
                _=relay.peek(&mut byte)=>continue,
                next=clients.accept()=>if let Ok((mut client,_))=next{
                    tokio::spawn(async move{
                        let _slot=slot;
                        let _=tokio::io::copy_bidirectional(&mut client,&mut relay).await;
                    });
                }
            }
        }
    });
    Ok(())
}
