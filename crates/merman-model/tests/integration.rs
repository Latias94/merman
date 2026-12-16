//! Consolidated integration test harness for `merman-model`.

#[path = "c4_numeric_parity_test.rs"]
mod c4_numeric_parity_test;

#[path = "packet_numeric_parity_test.rs"]
mod packet_numeric_parity_test;

#[path = "quadrant_numeric_parity_test.rs"]
mod quadrant_numeric_parity_test;

#[path = "radar_numeric_parity_test.rs"]
mod radar_numeric_parity_test;

#[path = "time_domain.rs"]
mod time_domain;

#[path = "wardley_numeric_parity_test.rs"]
mod wardley_numeric_parity_test;

#[path = "xychart_numeric_parity_test.rs"]
mod xychart_numeric_parity_test;
