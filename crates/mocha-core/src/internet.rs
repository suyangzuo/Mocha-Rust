use std::future::Future;
use std::time::Duration;

pub async fn probe_https(host: &str, timeout_ms: u64) -> bool {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(_) => return false,
    };
    client
        .head(format!("https://{host}/"))
        .header(
            reqwest::header::USER_AGENT,
            "Mozilla/5.0 (compatible; MochaExamMonitor/1.0)",
        )
        .send()
        .await
        .is_ok()
}

pub async fn check_internet_with<F, Fut>(hosts: &[&str], timeout_ms: u64, probe: F) -> bool
where
    F: Fn(String, u64) -> Fut,
    Fut: Future<Output = bool>,
{
    let futures = hosts
        .iter()
        .map(|host| probe((*host).to_string(), timeout_ms));
    futures_util::future::join_all(futures)
        .await
        .into_iter()
        .any(|ok| ok)
}

pub async fn check_internet_connection() -> bool {
    check_internet_with(
        &["www.baidu.com", "www.taobao.com"],
        2500,
        |host, timeout| async move { probe_https(&host, timeout).await },
    )
    .await
}
