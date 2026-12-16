use std::{
    sync::{Arc, Mutex},
    thread,
};

fn main() {
    let names = Arc::new(Mutex::new(Vec::new()));
    let names_for_thread = Arc::clone(&names);

    let handle = thread::spawn(move || {
        names_for_thread.lock().unwrap().push("from thread");
    });

    handle.join().unwrap();
    println!("{:?}", names.lock().unwrap());
}
