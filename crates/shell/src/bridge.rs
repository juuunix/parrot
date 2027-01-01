//! Bridge between the UI and the worker. Passes requests to the worker, and answers and events back to the UI.
//!
//! - UI to app: `{"id":1,"method":"script.list","params":{…}}`. The worker defines method and params
//! - App to UI: `Event`
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use parrot_core::client::{Client, Trouble};
use parrot_core::files::Files;
use parrot_core::json::{obj, Json};

/// Time limit for one connection attempt. After three failures the UI asks the user to restart the app
const TRY: Duration = Duration::from_secs(10);
/// How often to check the library folder again
const LOOK: Duration = Duration::from_secs(2);

/// Things to tell the UI
pub enum Event {
    /// Connection to the worker: which attempt this is, or 0 once connected
    Link(u32),
    /// Name and data of an event sent by the worker
    News(String, Json),
    /// Answer to a request: id, result, error
    Answer(f64, Json, Json),
}

pub struct Bridge {
    files: Files,
    /// Idle connections. There are several, so one slow request doesn't hold up the others
    idle: Mutex<Vec<Client>>,
    /// Tells the UI
    tell: Box<dyn Fn(Event) + Send + Sync>,
    pub in_front: AtomicBool,
}

impl Bridge {
    pub fn start(files: Files, tell: impl Fn(Event) + Send + Sync + 'static) -> Arc<Bridge> {
        let b = Arc::new(Bridge { files, idle: Mutex::default(), tell: Box::new(tell), in_front: AtomicBool::new(true) });
        let listener = b.clone();
        std::thread::spawn(move || listener.listen());
        let looker = b.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(LOOK);
            // Asking for the list makes the worker check the folder, and it sends library.changed if anything changed
            if looker.in_front.load(Ordering::Relaxed) { let _ = looker.call("script.list", obj([("limit", 0.into())])); }
        });
        b
    }

    fn listen(&self) {
        let (mut tries, mut patience) = (1u32, Duration::ZERO);
        loop {
            let watched = Client::reach(&self.files, "app", patience, TRY).and_then(|mut c| c.call("watch", Json::Null).map(|_| c));
            if let Ok(mut client) = watched {
                tries = 0;
                (self.tell)(Event::Link(0));
                while let Ok(news) = client.news() {
                    (self.tell)(Event::News(news.str("news").unwrap_or("").to_string(), news.get("data").cloned().unwrap_or(Json::Null)));
                }
            } else {
                std::thread::sleep(Duration::from_secs(1));
            }
            tries += 1;
            patience = Client::PATIENCE;
            (self.tell)(Event::Link(tries));
        }
    }

    pub fn call(&self, method: &str, params: Json) -> Result<Json, Trouble> {
        let mut tries = 0;
        loop {
            let rested = self.idle.lock().unwrap_or_else(PoisonError::into_inner).pop();
            // If the worker was replaced in the meantime, every idle connection is dead. Those don't count as attempts:
            // with three or more dead ones, we would give up without ever trying a new connection
            let mut client = match rested { Some(c) => c, None => { tries += 1; Client::reach(&self.files, "app", Client::PATIENCE, TRY)? } };
            match client.call(method, params.clone()) {
                Err(Trouble::Lost(e)) if tries == 3 => return Err(Trouble::Lost(e)),
                Err(Trouble::Lost(_)) => {}
                answer => { self.idle.lock().unwrap_or_else(PoisonError::into_inner).push(client); return answer; }
            }
        }
    }

    /// Handles a UI request on its own thread and tells the UI when it is done.
    pub fn ask(self: &Arc<Bridge>, message: &Json) {
        let id = message.num("id").unwrap_or(0.0);
        let (method, params) = (message.str("method").unwrap_or("").to_string(), message.get("params").cloned().unwrap_or(Json::Null));
        let b = self.clone();
        std::thread::spawn(move || {
            let (result, error) = match b.call(&method, params) {
                Ok(r) => (r, Json::Null),
                Err(Trouble::Refused(e)) => (Json::Null, e),
                // The system's error text isn't meant for users. Only say that the connection was lost
                Err(_) => (Json::Null, obj([("code", "".into()), ("title", "Lost the connection to the background worker.".into())])),
            };
            (b.tell)(Event::Answer(id, result, error));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    #[test]
    fn asks_again_even_when_every_resting_connection_was_cut() {
        let files = Files::open().unwrap();
        let files = Files::sandbox(files.data().parent().unwrap(), "bridge").unwrap();
        let socket = parrot_core::client::socket(&files);
        files.create_dir(socket.parent().unwrap()).unwrap();
        if socket.exists() { files.remove_file(&socket).unwrap(); }
        let door = UnixListener::bind(parrot_core::client::short(&socket).unwrap()).unwrap();
        // A worker that greets the first eight connections and then hangs up. Later ones get real answers
        std::thread::spawn(move || for (n, stream) in door.incoming().enumerate() {
            let mut stream = stream.unwrap();
            std::thread::spawn(move || {
                for (k, line) in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).enumerate() {
                    if n < 8 && k > 0 { return; }
                    let id = Json::parse(&line).unwrap().num("id").unwrap();
                    writeln!(stream, "{}", obj([("id", id.into()), ("result", "네".into())])).unwrap();
                }
            });
        });
        let rested = (0..8).map(|_| Client::connect(&files, "app").unwrap()).collect();
        let b = Bridge { files, idle: Mutex::new(rested), tell: Box::new(|_| {}), in_front: AtomicBool::new(true) };
        assert_eq!(b.call("script.read", Json::Null).unwrap(), "네".into());
        assert_eq!(b.idle.lock().unwrap().len(), 1);
    }
}
