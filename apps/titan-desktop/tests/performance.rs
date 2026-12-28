// Compile the new module's unit tests as an integration-test target without
// adding `mod performance;` to the application entry point.
#[path = "../src/performance.rs"]
mod performance;
