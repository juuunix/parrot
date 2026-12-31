// Rust functions (crates/shell) called by the Swift UI. All text is UTF-8 JSON.
#ifndef PARROT_SHELL_H
#define PARROT_SHELL_H
// Sets up the paths, and in dev builds the guard against writing outside .dev/. Returns NULL, or the reason if it fails (release it with parrot_free)
char *parrot_open(void);
// Connects to the worker and listens for events. They arrive through on_event on another thread
void parrot_start(void (*on_event)(const char *json));
// Sends a request to the worker. The answer arrives through on_event
void parrot_ask(double id, const char *method, const char *params);
// Things that finish right here on the Mac. Release the answer with parrot_free
char *parrot_do(const char *request);
void parrot_front(int yes);
void parrot_free(char *text);
#endif
