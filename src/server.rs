use std::time::Duration;

use mamenoki::{BeanstalkChannel, Statistics, TubeStatistics};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

pub struct ServerSnapshot {
    pub stats: Statistics,
    pub tubes: Vec<TubeSnapshot>,
}

pub struct TubeSnapshot {
    pub name: String,
    pub stats: Result<TubeStatistics, String>,
}

pub fn snapshot(address: &str) -> Result<ServerSnapshot, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Could not start the network runtime: {error}"))?;

    let result = runtime.block_on(async {
        tokio::time::timeout(REQUEST_TIMEOUT, fetch_snapshot(address))
            .await
            .map_err(|_| {
                format!(
                    "Server did not respond within {} seconds.",
                    REQUEST_TIMEOUT.as_secs()
                )
            })?
    });
    runtime.shutdown_background();
    result
}

async fn fetch_snapshot(address: &str) -> Result<ServerSnapshot, String> {
    let mut channel = BeanstalkChannel::connect(&address.to_string())
        .await
        .map_err(|error| format!("Could not connect: {error}"))?;
    let client = channel.create_client();

    // The channel and requests share this runtime and are dropped when the refresh finishes.
    tokio::spawn(async move { channel.run_channel().await });

    let stats = client
        .stats()
        .await
        .map_err(|error| format!("Could not load server stats: {error}"))?;
    let mut names = client
        .list_tubes()
        .await
        .map_err(|error| format!("Could not list tubes: {error}"))?;
    names.sort_unstable();

    let mut tubes = Vec::with_capacity(names.len());
    for name in names {
        let stats = if name.is_empty()
            || name
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        {
            Err("The server returned an invalid tube name.".to_string())
        } else {
            client
                .stats_tube(&name)
                .await
                .map_err(|error| error.to_string())
        };
        tubes.push(TubeSnapshot { name, stats });
    }

    Ok(ServerSnapshot { stats, tubes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
        process::{Child, Command},
        thread,
        time::Instant,
    };

    struct TestServer(Child);

    impl Drop for TestServer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    #[ignore = "requires a beanstalkd executable on PATH"]
    fn reads_live_server_without_reserving_jobs() {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = probe.local_addr().unwrap();
        drop(probe);
        let mut server = TestServer(
            Command::new("beanstalkd")
                .args(["-l", "127.0.0.1", "-p", &address.port().to_string()])
                .spawn()
                .expect("start beanstalkd on a temporary port"),
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        let socket = loop {
            assert!(server.0.try_wait().unwrap().is_none(), "beanstalkd exited");
            match TcpStream::connect(address) {
                Ok(socket) => break socket,
                Err(error) if Instant::now() >= deadline => panic!("{error}"),
                Err(_) => thread::sleep(Duration::from_millis(25)),
            }
        };
        socket.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
        socket.set_write_timeout(Some(REQUEST_TIMEOUT)).unwrap();
        let mut producer = BufReader::new(socket);
        producer
            .get_mut()
            .write_all(b"use integration-test\r\nput 0 0 60 5\r\nhello\r\n")
            .unwrap();

        let mut reply = String::new();
        producer.read_line(&mut reply).unwrap();
        assert_eq!(reply, "USING integration-test\r\n");
        reply.clear();
        producer.read_line(&mut reply).unwrap();
        let job_id: u64 = reply
            .trim_end()
            .strip_prefix("INSERTED ")
            .expect("seed job was inserted")
            .parse()
            .unwrap();

        let data = snapshot(&address.to_string()).unwrap();
        assert!(!data.stats.version.is_empty());
        assert_eq!(data.stats.jobs_ready, 1);
        let tube = data
            .tubes
            .iter()
            .find(|tube| tube.name == "integration-test")
            .expect("snapshot should include the seeded tube");
        let stats = tube.stats.as_ref().unwrap();
        assert_eq!(stats.jobs_ready, 1);
        assert_eq!(stats.jobs_reserved, 0);
        assert_eq!(stats.jobs_delayed, 0);
        assert_eq!(stats.jobs_buried, 0);
        assert_eq!(stats.total_jobs, 1);

        write!(producer.get_mut(), "peek {job_id}\r\n").unwrap();
        reply.clear();
        producer.read_line(&mut reply).unwrap();
        assert_eq!(reply, format!("FOUND {job_id} 5\r\n"));
        reply.clear();
        producer.read_line(&mut reply).unwrap();
        assert_eq!(reply, "hello\r\n");
    }

    #[test]
    fn times_out_when_server_stalls() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let result = snapshot(&listener.local_addr().unwrap().to_string());
        assert!(matches!(result, Err(message) if message.contains("did not respond")));
    }

    #[test]
    fn reports_connection_refusal() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);

        let result = snapshot(&address.to_string());
        assert!(matches!(result, Err(message) if message.starts_with("Could not connect")));
    }
}
