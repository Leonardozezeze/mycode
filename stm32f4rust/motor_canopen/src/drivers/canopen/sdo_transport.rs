//! 快速和分段 SDO 共用的发送、回包匹配和超时。

use core::cell::Cell;

use canopen_rs::{Address, Error, NodeId, sdo, transport::cob_id};
use embassy_stm32::can::Frame;
use embassy_sync::{
    blocking_mutex::{Mutex as BlockingMutex, raw::CriticalSectionRawMutex},
    mutex::{Mutex, MutexGuard},
    signal::Signal,
};
use embassy_time::{Duration, Instant, with_deadline};

use super::{CanopenError, canopen::send_timed_frame, config::CANOPEN_SDO_TIMEOUT_MS};
use crate::drivers::can::CanLink;

const SDO_TIMEOUT: Duration = Duration::from_millis(CANOPEN_SDO_TIMEOUT_MS);
const COMMAND_MASK: u8 = 0xe0;
const ABORT_RESPONSE: u8 = 0x80;

#[derive(Clone, Copy)]
#[repr(u8)]
enum ResponseKind {
    UploadInit = 0x40,
    DownloadInit = 0x60,
    UploadSegment = 0x00,
    DownloadSegment = 0x20,
}

impl ResponseKind {
    fn for_request(command: u8) -> Result<Self, CanopenError> {
        match command & COMMAND_MASK {
            0x40 => Ok(Self::UploadInit),
            0x20 => Ok(Self::DownloadInit),
            0x60 => Ok(Self::UploadSegment),
            0x00 => Ok(Self::DownloadSegment),
            _ => Err(CanopenError::Protocol(Error::UnexpectedCommand)),
        }
    }
}

#[derive(Clone, Copy)]
struct PendingResponse {
    cob_id: u16,
    address: Address,
    kind: ResponseKind,
    deadline: Instant,
}

impl PendingResponse {
    fn matches(&self, id: u16, data: &sdo::SdoPayload) -> bool {
        let command = data[0];
        if id != self.cob_id
            || (command != ABORT_RESPONSE && command & COMMAND_MASK != self.kind as u8)
            || Instant::now() >= self.deadline
        {
            return false;
        }

        // 普通分段帧的后续字节是数据，初始应答和 Abort 才带对象地址。
        if command == ABORT_RESPONSE
            || matches!(
                self.kind,
                ResponseKind::UploadInit | ResponseKind::DownloadInit
            )
        {
            let index = u16::from_le_bytes([data[1], data[2]]);
            return self.address == Address::new(index, data[3]);
        }
        true
    }
}

pub(super) struct SdoTransport {
    link: &'static CanLink,
    transfer: Mutex<CriticalSectionRawMutex, ()>,
    pending: BlockingMutex<CriticalSectionRawMutex, Cell<Option<PendingResponse>>>,
    response: Signal<CriticalSectionRawMutex, sdo::SdoPayload>,
}

impl SdoTransport {
    pub(super) const fn new(link: &'static CanLink) -> Self {
        Self {
            link,
            transfer: Mutex::new(()),
            pending: BlockingMutex::new(Cell::new(None)),
            response: Signal::new(),
        }
    }

    pub(super) async fn begin(
        &self,
        node: NodeId,
        address: Address,
    ) -> Result<SdoSession<'_>, CanopenError> {
        if node == NodeId::BROADCAST {
            return Err(CanopenError::Protocol(Error::InvalidNodeId));
        }
        let transfer = self.transfer.lock().await;
        Ok(SdoSession {
            transport: self,
            node,
            address,
            deadline: Instant::now() + SDO_TIMEOUT,
            _transfer: transfer,
        })
    }

    pub(super) fn on_response(&self, frame: &Frame) -> bool {
        if frame.header().rtr() {
            return false;
        }
        let Some(id) = cob_id(frame) else {
            return false;
        };
        let Ok(data) = <&sdo::SdoPayload>::try_from(frame.data()) else {
            return false;
        };
        self.pending.lock(|pending| {
            let Some(expected) = pending.get() else {
                return false;
            };
            if !expected.matches(id, data) {
                return false;
            }
            pending.set(None);
            self.response.signal(*data);
            true
        })
    }
}

pub(super) struct SdoSession<'a> {
    transport: &'a SdoTransport,
    node: NodeId,
    address: Address,
    deadline: Instant,
    _transfer: MutexGuard<'a, CriticalSectionRawMutex, ()>,
}

impl SdoSession<'_> {
    pub(super) async fn exchange(
        &mut self,
        request: &sdo::SdoPayload,
    ) -> Result<sdo::SdoPayload, CanopenError> {
        let kind = ResponseKind::for_request(request[0])?;
        if Instant::now() >= self.deadline {
            return Err(CanopenError::Timeout);
        }

        let transport = self.transport;
        transport.response.reset();
        transport.pending.lock(|pending| {
            pending.set(Some(PendingResponse {
                cob_id: sdo::response_cob_id(self.node),
                address: self.address,
                kind,
                deadline: self.deadline,
            }));
        });
        let _clear_pending = ClearPending(transport);

        // 先登记回包条件，再入发送队列。
        send_timed_frame(
            transport.link,
            sdo::request_cob_id(self.node),
            request,
            self.deadline,
        )?;
        with_deadline(self.deadline, transport.response.wait())
            .await
            .map_err(|_| CanopenError::Timeout)
    }
}

struct ClearPending<'a>(&'a SdoTransport);

impl Drop for ClearPending<'_> {
    fn drop(&mut self) {
        self.0.pending.lock(|pending| pending.set(None));
    }
}
