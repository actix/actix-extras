//! Apply a single capacity limit to all clones of a worker-local sender.

use std::{
    cell::RefCell,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

use futures_core::Stream;
use futures_sink::Sink;
use local_channel::mpsc;
use slab::Slab;

use super::{Closed, Message};

pub(crate) fn channel(capacity: usize) -> (LocalSender, LocalReceiver) {
    let (tx, rx) = mpsc::channel();
    let slots = Rc::new(RefCell::new(Slots {
        available: capacity,
        closed: false,
        waiters: Slab::new(),
    }));

    (
        LocalSender {
            tx,
            slots: slots.clone(),
            reserved: false,
            waiter: None,
        },
        LocalReceiver { rx, slots },
    )
}

struct Slots {
    // A slot is occupied from poll_ready() until the receiver takes the message.
    available: usize,
    closed: bool,
    waiters: Slab<Option<Waker>>,
}

impl Slots {
    fn wake_waiters(&mut self) {
        // A pending send can be cancelled without dropping its session. Wake all waiters
        // so a cancelled send cannot hold up another clone.
        for (_, waiter) in &mut self.waiters {
            if let Some(waker) = waiter.take() {
                waker.wake();
            }
        }
    }

    fn release(&mut self) {
        self.available += 1;
        if self.available == 1 {
            self.wake_waiters();
        }
    }

    fn close(&mut self) {
        self.closed = true;
        self.wake_waiters();
    }
}

pub struct LocalSender {
    tx: mpsc::Sender<Message>,
    slots: Rc<RefCell<Slots>>,
    reserved: bool,
    waiter: Option<usize>,
}

impl Clone for LocalSender {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            slots: self.slots.clone(),
            reserved: false,
            waiter: None,
        }
    }
}

impl Drop for LocalSender {
    fn drop(&mut self) {
        let mut slots = self.slots.borrow_mut();
        if let Some(key) = self.waiter {
            slots.waiters.remove(key);
        }
        if self.reserved {
            slots.release();
        }
    }
}

impl Sink<Message> for LocalSender {
    type Error = Closed;

    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        let this = self.get_mut();
        let mut slots = this.slots.borrow_mut();

        if slots.closed {
            return Poll::Ready(Err(Closed));
        }

        if !this.reserved {
            if slots.available == 0 {
                let key = *this
                    .waiter
                    .get_or_insert_with(|| slots.waiters.insert(None));
                slots.waiters[key] = Some(cx.waker().clone());
                return Poll::Pending;
            }

            if let Some(key) = this.waiter.take() {
                slots.waiters.remove(key);
            }
            slots.available -= 1;
            this.reserved = true;
        }

        Poll::Ready(Ok(()))
    }

    fn start_send(mut self: Pin<&mut Self>, item: Message) -> Result<(), Closed> {
        assert!(self.reserved, "call poll_ready() before start_send()");
        self.reserved = false;
        self.tx.send(item).map_err(|_| Closed)
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Closed>> {
        self.tx.close();
        self.slots.borrow_mut().close();
        Poll::Ready(Ok(()))
    }
}

pub(crate) struct LocalReceiver {
    rx: mpsc::Receiver<Message>,
    slots: Rc<RefCell<Slots>>,
}

impl Stream for LocalReceiver {
    type Item = Message;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Message>> {
        let item = Pin::new(&mut self.rx).poll_next(cx);
        if matches!(item, Poll::Ready(Some(_))) {
            self.slots.borrow_mut().release();
        }
        item
    }
}

impl Drop for LocalReceiver {
    fn drop(&mut self) {
        self.slots.borrow_mut().close();
    }
}
