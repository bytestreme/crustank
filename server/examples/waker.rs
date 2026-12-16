use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        mpsc::{Sender, channel},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::Duration,
};

struct Event {
    happened: bool,
    waker: Option<Waker>,
}

struct WaitForEvent {
    event: Arc<Mutex<Event>>,
}

impl Future for WaitForEvent {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut event = self.event.lock().unwrap();
        if event.happened {
            println!("  poll: event happened, Ready");
            Poll::Ready(())
        } else {
            println!("  poll: nothing yet, saving waker, Pending");
            event.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

struct QueueWaker {
    run_queue: Sender<()>,
}

impl Wake for QueueWaker {
    fn wake(self: Arc<Self>) {
        println!("wake: task goes to the run queue");
        self.run_queue.send(()).unwrap();
    }
}

fn main() {
    let event = Arc::new(Mutex::new(Event {
        happened: false,
        waker: None,
    }));

    let event_source = event.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(2));
        println!("event source: event happened");
        let mut event = event_source.lock().unwrap();
        event.happened = true;
        if let Some(waker) = event.waker.take() {
            waker.wake();
        }
    });

    let (run_queue, tasks) = channel();
    let waker = Waker::from(Arc::new(QueueWaker {
        run_queue: run_queue.clone(),
    }));
    let mut cx = Context::from_waker(&waker);
    let mut task = Box::pin(WaitForEvent { event });

    run_queue.send(()).unwrap();
    while tasks.recv().is_ok() {
        println!("executor: took the task from the queue");
        if task.as_mut().poll(&mut cx).is_ready() {
            println!("executor: task finished");
            break;
        }
        println!("executor: queue is empty, sleeping");
    }
}
