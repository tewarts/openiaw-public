//! OpenIAW core: the Marelli IAW diagnostic protocol and the facts it runs on, with no UI.
//!
//! Every ECU fact comes from the family definition files (`iaw-core/families/`, built in), loaded and validated
//! by [`families`].

pub mod actuator;
pub mod burst;
pub mod capread;
pub mod capture;
pub mod eprom;
pub mod leadcheck;
pub mod f40;
pub mod faults;
pub mod families;
pub mod formulas;
pub mod idframe;
pub mod kwp;
pub mod link;
pub mod logfile;
pub mod poller;
pub mod sanity;
pub mod scheduler;
pub mod session;
pub mod vin;
pub mod wideband;
