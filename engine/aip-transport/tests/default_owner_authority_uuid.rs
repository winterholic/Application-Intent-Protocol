mod default_owner_authority_common;
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn uuid_actor_default_keeps_explicit_bound_owner_contract() {
    default_owner_authority_common::run(true).await;
}
