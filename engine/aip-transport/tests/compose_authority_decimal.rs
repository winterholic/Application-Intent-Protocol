mod compose_authority_common;
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn composition_retains_operator_authority_decimal_wire() {
    compose_authority_common::run(spike_v2_read::id_wire::IdWire::DecimalString, "decimal").await;
}
