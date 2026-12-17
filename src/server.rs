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

#[derive(Clone, Copy)]
pub enum JobQueue {
    Ready,
    Delayed,
    Buried,
}

impl JobQueue {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Delayed => "delayed",
            Self::Buried => "buried",
        }
    }
}

pub fn peek(address: &str, tube: &str, queue: JobQueue) -> Result<Option<Job>, String> {
    if !valid_tube_name(tube) {
        return Err("The server returned an invalid tube name.".to_string());
    }

    run_request(async {
        let client = connect(address).await?;
        client
            .use_tube(tube)
            .await
            .map_err(|error| format!("Could not select tube: {error}"))?;
        let job = match queue {
            JobQueue::Ready => client.peek_ready().await,
            JobQueue::Delayed => client.peek_delayed().await,
            JobQueue::Buried => client.peek_buried().await,
        };
        job.map_err(|error| format!("Could not peek at a {} job: {error}", queue.name()))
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
            .write_all(b"use integration-test\r\n")
            .unwrap();
        assert_eq!(read_reply(&mut producer), "USING integration-test\r\n");
        let job_id = put_job(&mut producer, 0, "hello");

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
        assert!(
            peek(&endpoint, "default", JobQueue::Ready)
                .unwrap()
                .is_none()
        );
        let peeked = peek(&endpoint, "integration-test", JobQueue::Ready)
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
            assert_eq!(read_reply(&mut worker), expected);
        }
        assert!(
            peek(&endpoint, "integration-test", JobQueue::Ready)
                .unwrap()
                .is_none()
        );

        let delayed_id = put_job(&mut producer, 600, "delayed payload");
        let buried_id = put_job(&mut producer, 0, "buried payload");
        worker
            .get_mut()
            .write_all(b"reserve-with-timeout 0\r\n")
            .unwrap();
        assert_eq!(
            read_reply(&mut worker),
            format!("RESERVED {buried_id} 14\r\n")
        );
        assert_eq!(read_reply(&mut worker), "buried payload\r\n");
        write!(worker.get_mut(), "bury {buried_id} 0\r\n").unwrap();
        assert_eq!(read_reply(&mut worker), "BURIED\r\n");

        for (queue, id, payload) in [
            (JobQueue::Delayed, delayed_id, "delayed payload"),
            (JobQueue::Buried, buried_id, "buried payload"),
        ] {
            assert!(peek(&endpoint, "default", queue).unwrap().is_none());
            let job = peek(&endpoint, "integration-test", queue).unwrap().unwrap();
            assert_eq!(job.id, id);
            assert_eq!(job.payload, payload);

            let stats = run_request(async {
                connect(&endpoint)
                    .await?
                    .stats_job(id)
                    .await
                    .map_err(|error| error.to_string())
            })
            .unwrap();
            assert_eq!(stats.state, queue.name());
        }
    }

    fn put_job(producer: &mut BufReader<TcpStream>, delay: u32, payload: &str) -> u64 {
        write!(
            producer.get_mut(),
            "put 0 {delay} 60 {}\r\n{payload}\r\n",
            payload.len()
        )
        .unwrap();
        read_reply(producer)
            .trim_end()
            .strip_prefix("INSERTED ")
            .expect("seed job was inserted")
            .parse()
            .unwrap()
    }

    fn read_reply(connection: &mut BufReader<TcpStream>) -> String {
        let mut reply = String::new();
        connection.read_line(&mut reply).unwrap();
        reply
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
