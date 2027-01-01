mod rest_http_common;
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rest_aliases_cross_real_http_decimal_wire() {
    rest_http_common::run(spike_v2_read::id_wire::IdWire::DecimalString, "decimal").await;
}
