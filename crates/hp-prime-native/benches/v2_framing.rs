//! Protocol V2 real-size framing & transfer throughput benchmark over `MockTransport`.
//!
//! Run with: `cargo bench -p hp-prime-native`

use hp_prime_native::hpfile::{PreparedSendFile, PrimeFileType};
use hp_prime_native::protocol::{cmd, PrimeClient};
use hp_prime_native::transport::MockTransport;
use std::hint::black_box;
use std::time::Instant;

fn bench_payload(size_bytes: usize, iterations: usize) {
    let payload = vec![0xA5u8; size_bytes];
    let file = PreparedSendFile {
        calc_name: "BenchApp".into(),
        file_type: PrimeFileType::App,
        data: payload,
    };

    let mut total_elapsed = std::time::Duration::ZERO;
    let mut total_reports = 0usize;

    for _ in 0..iterations {
        let mock = MockTransport::new(1024);

        let mut info_vtl = vec![cmd::GET_INFOS, 0x01];
        let body = b"BenchmarkMock".to_vec();
        info_vtl.extend_from_slice(&(body.len() as u32).to_be_bytes());
        info_vtl.extend_from_slice(&body);
        mock.push_virtual_response(&info_vtl);

        let mut ack = vec![0u8; 1024];
        ack[0] = 0xFE;
        ack[1] = 0x01;
        ack[2] = 0xFF;
        mock.responses.lock().unwrap().push_back(ack);
        mock.push_virtual_response(&[cmd::CHECK_READY]);

        let mut client = PrimeClient::new(mock.clone());
        let start = Instant::now();
        client
            .send_file(black_box(&file))
            .expect("Protocol V2 mock transfer must succeed");
        total_elapsed += start.elapsed();
        total_reports = mock.sent_reports.lock().unwrap().len();
    }

    let avg_ms = (total_elapsed.as_secs_f64() * 1000.0) / (iterations as f64);
    let mb_per_s = ((size_bytes as f64) / (1024.0 * 1024.0))
        / (total_elapsed.as_secs_f64() / iterations as f64);
    println!(
        "{:>9} B | {:>5} HID reports | avg {:>7.2} ms | {:>7.2} MiB/s (MockTransport 1024B)",
        size_bytes, total_reports, avg_ms, mb_per_s
    );
}

fn main() {
    println!("=== Protocol V2 Real-Size Framing Benchmark (MockTransport, OUT=1024B) ===");
    bench_payload(256 * 1024, 5);
    bench_payload(512 * 1024, 3);
    bench_payload(1024 * 1024, 2);
    bench_payload(4 * 1024 * 1024, 1);
}
