use std::{future::Future, time::Duration};

use mamenoki::{BeanstalkChannel, BeanstalkClient, Job, Statistics, TubeStatistics};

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
    run_request(fetch_snapshot(address))
}

pub fn peek_ready(address: &str, tube: &str) -> Result<Option<Job>, String> {
    if !valid_tube_name(tube) {
        return Err("The server returned an invalid tube name.".to_string());
    }

    run_request(async {
        let client = connect(address).await?;
        client
            .use_tube(tube)
            .await
            .map_err(|error| format!("Could not select tube: {error}"))?;
        client
            .peek_ready()
            .await
            .map_err(|error| format!("Could not peek at a ready job: {error}"))
    })
}

fn valid_tube_name(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-+/;.$_()".contains(&byte))
}

fn run_request<T>(request: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Could not start the network runtime: {error}"))?;

    let result = runtime.block_on(async {
        tokio::time::timeout(REQUEST_TIMEOUT, request)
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

async fn connect(address: &str) -> Result<BeanstalkClient, String> {
    let mut channel = BeanstalkChannel::connect(&address.to_string())
        .await
        .map_err(|error| format!("Could not connect: {error}"))?;
    let client = channel.create_client();

    // Each operation owns its connection until the request runtime shuts down.
    tokio::spawn(async move { channel.run_channel().await });
    Ok(client)
}

async fn fetch_snapshot(address: &str) -> Result<ServerSnapshot, String> {
    let client = connect(address).await?;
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
        let stats = if !valid_tube_name(&name) {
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
    fn validates_tube_names_before_sending_commands() {
        for name in ["default", "queue-01/+;.$_()", &"x".repeat(200)] {
            assert!(valid_tube_name(name), "{name:?}");
        }
        for name in [
            "",
            "-queue",
            "with space",
            "foo\r\nreserve",
            "café",
            &"x".repeat(201),
        ] {
            assert!(!valid_tube_name(name), "{name:?}");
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

        let endpoint = address.to_string();
        assert!(peek_ready(&endpoint, "default").unwrap().is_none());
        let peeked = peek_ready(&endpoint, "integration-test")
            .unwrap()
            .expect("the selected tube has a ready job");
        assert_eq!(peeked.id, job_id);
        assert_eq!(peeked.payload, "hello");

        let socket = TcpStream::connect(address).unwrap();
        socket.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
        socket.set_write_timeout(Some(REQUEST_TIMEOUT)).unwrap();
        let mut worker = BufReader::new(socket);
        worker
            .get_mut()
            .write_all(b"watch integration-test\r\nignore default\r\nreserve-with-timeout 0\r\n")
            .unwrap();
        for expected in [
            "WATCHING 2\r\n",
            "WATCHING 1\r\n",
            &format!("RESERVED {job_id} 5\r\n"),
            "hello\r\n",
        ] {
            reply.clear();
            worker.read_line(&mut reply).unwrap();
            assert_eq!(reply, expected);
        }
        assert!(peek_ready(&endpoint, "integration-test").unwrap().is_none());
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
