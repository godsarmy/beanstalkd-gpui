use std::{
    future::Future,
    time::{Duration, Instant},
};

use mamenoki::{
    BeanstalkChannel, BeanstalkClient, BeanstalkError, Job, JobStatistics, Statistics,
    TubeStatistics,
};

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

pub struct JobDetails {
    pub stats: JobStatistics,
    pub payload: String,
}

pub fn lookup_job(address: &str, id: u64) -> Result<Option<JobDetails>, String> {
    run_request(async {
        let client = connect(address).await?;
        let job = job_response(client.peek(id).await)
            .map_err(|error| format!("Could not read job payload: {error}"))?;
        let Some(job) = job else {
            return Ok(None);
        };
        let stats = job_response(client.stats_job(id).await)
            .map_err(|error| format!("Could not read job stats: {error}"))?;

        // The job can be deleted between peek and stats-job.
        Ok(stats.map(|stats| JobDetails {
            stats,
            payload: job.payload,
        }))
    })
}

fn job_response<T>(response: Result<T, BeanstalkError>) -> Result<Option<T>, BeanstalkError> {
    match response {
        Ok(value) => Ok(Some(value)),
        Err(BeanstalkError::UnexpectedResponse(_, ref raw)) if raw.trim_end() == "NOT_FOUND" => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn valid_tube_name(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-+/;.$_()".contains(&byte))
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("Could not start the network runtime: {error}"))
}

fn run_request<T>(request: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    run_action(bounded(request))
}

async fn bounded<T>(request: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(REQUEST_TIMEOUT, request)
        .await
        .map_err(|_| {
            format!(
                "Server did not respond within {} seconds.",
                REQUEST_TIMEOUT.as_secs()
            )
        })?
}

async fn mutation(
    request: impl Future<Output = mamenoki::BeanstalkResult>,
) -> Result<String, String> {
    match tokio::time::timeout(REQUEST_TIMEOUT, request).await {
        Ok(Ok(reply)) => Ok(reply),
        Ok(Err(BeanstalkError::UnexpectedResponse(_, reply))) => {
            Err(format!("Server replied: {}", reply.trim()))
        }
        Ok(Err(_)) | Err(_) => {
            Err("Outcome unknown. Check the job or queue before retrying.".into())
        }
    }
}

pub struct SendOptions {
    pub priority: u32,
    pub delay: u32,
    pub time_to_run: u32,
}

pub fn send(
    address: &str,
    tube: &str,
    payload: String,
    options: SendOptions,
) -> Result<String, String> {
    if !valid_tube_name(tube) {
        return Err("Enter a valid tube name.".into());
    }

    run_action(async {
        let client = bounded(connect(address)).await?;
        bounded(async {
            client
                .use_tube(tube)
                .await
                .map_err(|error| error.to_string())
        })
        .await?;
        let config = mamenoki::PutCommandConfig {
            priority: options.priority,
            delay: options.delay,
            time_to_run: options.time_to_run,
        };
        match mutation(client.put_with_config(payload, config)).await {
            Ok(reply) => Ok(format!(
                "Sent job #{} to {tube}.",
                reply.trim().trim_start_matches("INSERTED ")
            )),
            Err(error) if error.starts_with("Server replied: BURIED ") => {
                let id = error.trim_start_matches("Server replied: BURIED ");
                Ok(format!(
                    "Job #{id} was sent to {tube} and buried by the server."
                ))
            }
            Err(error) => Err(error),
        }
    })
}

fn run_action<T>(request: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    let runtime = runtime()?;
    let result = runtime.block_on(request);
    runtime.shutdown_background();
    result
}

pub struct Reservation {
    runtime: tokio::runtime::Runtime,
    client: BeanstalkClient,
    pub job: Job,
    pub tube: String,
    pub expires_at: Instant,
    priority: u32,
}

pub fn consume(address: &str, tube: String) -> Result<Option<Reservation>, String> {
    if !valid_tube_name(&tube) {
        return Err("Enter a valid tube name.".into());
    }
    let runtime = runtime()?;
    let result = runtime.block_on(bounded(async {
        let client = connect(address).await?;
        if tube != "default" {
            client
                .watch_tube(&tube)
                .await
                .map_err(|error| error.to_string())?;
            client
                .ignore_tube("default")
                .await
                .map_err(|error| error.to_string())?;
        }
        let job = match client.reserve_with_timeout(0).await {
            Ok(job) => job,
            Err(BeanstalkError::ReservationTimeout) => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        // The reservation starts on the server before this reply arrives.
        let reservation_received_at = Instant::now();
        let stats = client
            .stats_job(job.id)
            .await
            .map_err(|error| error.to_string())?;
        let expires_at =
            reservation_received_at + Duration::from_secs(u64::from(stats.time_to_run));
        Ok(Some((client, job, stats.priority, expires_at)))
    }));
    match result {
        Ok(Some((client, job, priority, expires_at))) => Ok(Some(Reservation {
            runtime,
            client,
            job,
            tube,
            expires_at,
            priority,
        })),
        other => {
            runtime.shutdown_background();
            other.map(|_| None)
        }
    }
}

impl Reservation {
    pub fn defer(self, delay: u32) -> Result<String, String> {
        let id = self.job.id;
        let config = mamenoki::ReleaseCommandConfig {
            priority: self.priority,
            delay,
        };
        let result = self.runtime.block_on(async {
            // Confirm this connection still owns the reservation before changing it.
            bounded(async {
                self.client
                    .touch(id)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await?;
            mutation(self.client.release_with_config(id, config)).await
        });
        result.map(|_| format!("Deferred job #{id} for {delay} seconds."))
    }

    pub fn cancel(self) -> Result<String, String> {
        let id = self.job.id;
        self.runtime.block_on(async {
            bounded(async {
                self.client
                    .touch(id)
                    .await
                    .map_err(|error| error.to_string())
            })
            .await?;
            mutation(self.client.delete(id)).await?;
            Ok(format!("Canceled job #{id}."))
        })
    }
}

pub fn cancel(address: &str, id: u64) -> Result<String, String> {
    run_action(async {
        let client = bounded(connect(address)).await?;
        mutation(client.delete(id)).await?;
        Ok(format!("Canceled job #{id}."))
    })
}

pub fn make_ready(address: &str, id: u64) -> Result<String, String> {
    run_action(async {
        let client = bounded(connect(address)).await?;
        mutation(client.kick_job(id)).await?;
        Ok(format!("Job #{id} was made ready."))
    })
}

pub fn delay_job(address: &str, id: u64, delay: u32) -> Result<String, String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run_action(async {
        let (mut socket, priority) = bounded(async {
            let client = connect(address).await?;
            let stats =
                job_response(client.stats_job(id).await).map_err(|error| error.to_string())?;
            let Some(stats) = stats.filter(|stats| stats.state == "ready") else {
                return Err(format!("Job #{id} is no longer ready."));
            };

            // mamenoki does not expose reserve-job. Keep the same connection for release.
            let socket = tokio::net::TcpStream::connect(address)
                .await
                .map_err(|error| format!("Could not connect: {error}"))?;
            let mut connection = BufReader::new(socket);
            connection
                .write_all(format!("reserve-job {id}\r\n").as_bytes())
                .await
                .map_err(|error| error.to_string())?;
            let mut reply = String::new();
            connection
                .read_line(&mut reply)
                .await
                .map_err(|error| error.to_string())?;
            let bytes = reply
                .strip_prefix(&format!("RESERVED {id} "))
                .and_then(|length| length.trim_end().parse::<u64>().ok())
                .and_then(|length| length.checked_add(2))
                .ok_or_else(|| match reply.trim() {
                    "NOT_FOUND" => {
                        format!("Job #{id} could not be reserved. Its state may have changed.")
                    }
                    "UNKNOWN_COMMAND" => {
                        "This server does not support reserving a job by ID.".into()
                    }
                    "" => "The server closed the reservation connection.".into(),
                    other => format!("Could not reserve job #{id}. Server replied: {other}"),
                })?;
            let drained =
                tokio::io::copy(&mut (&mut connection).take(bytes), &mut tokio::io::sink())
                    .await
                    .map_err(|error| error.to_string())?;
            if drained != bytes {
                return Err("The server closed the reservation connection.".into());
            }
            Ok((connection, stats.priority))
        })
        .await?;
        let release = async {
            socket
                .write_all(format!("release {id} {priority} {delay}\r\n").as_bytes())
                .await?;
            let mut reply = String::new();
            socket.read_line(&mut reply).await?;
            Ok::<_, std::io::Error>(reply)
        };
        match tokio::time::timeout(REQUEST_TIMEOUT, release).await {
            Ok(Ok(reply)) if reply == "RELEASED\r\n" => {
                Ok(format!("Delayed job #{id} by {delay} seconds."))
            }
            Ok(Ok(reply)) if reply == "BURIED\r\n" => {
                Err(format!("The server buried job #{id} while releasing it."))
            }
            Ok(Ok(reply)) if !reply.is_empty() => Err(format!(
                "Could not delay job #{id}. Server replied: {}",
                reply.trim()
            )),
            _ => Err("Outcome unknown. Check the job before retrying.".into()),
        }
    })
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

        let looked_up = lookup_job(&endpoint, job_id).unwrap().unwrap();
        assert_eq!(looked_up.stats.id, job_id);
        assert_eq!(looked_up.stats.tube, "integration-test");
        assert_eq!(looked_up.stats.state, "ready");
        assert_eq!(looked_up.stats.priority, 0);
        assert_eq!(looked_up.payload, "hello");
        assert!(lookup_job(&endpoint, job_id + 1).unwrap().is_none());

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
        write!(worker.get_mut(), "delete {job_id}\r\n").unwrap();
        assert_eq!(read_reply(&mut worker), "DELETED\r\n");
        assert!(lookup_job(&endpoint, job_id).unwrap().is_none());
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

        for id in [delayed_id, buried_id] {
            make_ready(&endpoint, id).unwrap();
            let job = lookup_job(&endpoint, id).unwrap().unwrap();
            assert_eq!(job.stats.state, "ready");
        }

        let send_message = || {
            send(
                &endpoint,
                "action-test",
                "{\"source\":\"integration\"}".into(),
                SendOptions {
                    priority: 812,
                    delay: 0,
                    time_to_run: 60,
                },
            )
        };
        let sent = send_message().unwrap();
        let reserved = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        let reserved_id = reserved.job.id;
        assert_eq!(sent, format!("Sent job #{reserved_id} to action-test."));
        assert_eq!(reserved.job.payload, "{\"source\":\"integration\"}");
        assert_eq!(
            lookup_job(&endpoint, reserved_id)
                .unwrap()
                .unwrap()
                .stats
                .state,
            "reserved"
        );
        assert!(consume(&endpoint, "action-test".into()).unwrap().is_none());

        reserved.defer(60).unwrap();
        let deferred = lookup_job(&endpoint, reserved_id).unwrap().unwrap();
        assert_eq!(deferred.stats.state, "delayed");
        assert_eq!(deferred.stats.priority, 812);
        assert_eq!(deferred.stats.delay, 60);
        assert!(consume(&endpoint, "action-test".into()).unwrap().is_none());
        cancel(&endpoint, reserved_id).unwrap();
        assert!(lookup_job(&endpoint, reserved_id).unwrap().is_none());

        send_message().unwrap();
        let target = peek(&endpoint, "action-test", JobQueue::Ready)
            .unwrap()
            .unwrap();
        send_message().unwrap();
        delay_job(&endpoint, target.id, 60).unwrap();
        let delayed = lookup_job(&endpoint, target.id).unwrap().unwrap();
        assert_eq!(delayed.stats.state, "delayed");
        assert_eq!(delayed.stats.priority, 812);
        assert_eq!(delayed.stats.delay, 60);
        assert!(delay_job(&endpoint, target.id, 30).is_err());
        let other = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        assert_ne!(other.job.id, target.id);
        assert!(delay_job(&endpoint, other.job.id, 30).is_err());
        other.cancel().unwrap();
        cancel(&endpoint, target.id).unwrap();

        send_message().unwrap();
        let reserved = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        let id = reserved.job.id;
        reserved.cancel().unwrap();
        assert!(lookup_job(&endpoint, id).unwrap().is_none());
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
    fn lookup_handles_deletion_between_payload_and_stats() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let result = thread::scope(|scope| {
            let server = scope.spawn(|| {
                let (socket, _) = listener.accept().unwrap();
                socket.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
                socket.set_write_timeout(Some(REQUEST_TIMEOUT)).unwrap();
                let mut connection = BufReader::new(socket);
                assert_eq!(read_reply(&mut connection), "peek 42\r\n");
                connection
                    .get_mut()
                    .write_all(b"FOUND 42 5\r\nhello\r\n")
                    .unwrap();
                assert_eq!(read_reply(&mut connection), "stats-job 42\r\n");
                connection.get_mut().write_all(b"NOT_FOUND\r\n").unwrap();
            });
            let result = lookup_job(&address, 42);
            server.join().unwrap();
            result
        });
        assert!(result.unwrap().is_none());
    }

    #[test]
    fn reports_connection_refusal() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);

        let result = snapshot(&address.to_string());
        assert!(matches!(result, Err(message) if message.starts_with("Could not connect")));
        let lookup = lookup_job(&address.to_string(), 42);
        assert!(matches!(lookup, Err(message) if message.starts_with("Could not connect")));
    }
}
