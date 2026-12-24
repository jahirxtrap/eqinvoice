mod book;
mod desk;
mod documents;
mod errors;
mod model;
mod requests;
mod server;
mod settings;

pub use server::serve;

#[cfg(test)]
mod tests;
