use std::{
    future::Future,
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use mamenoki::{
    BeanstalkChannel, BeanstalkClient, BeanstalkError, JobStatistics, Statistics, TubeStatistics,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};

use crate::preview::Payload;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

pub struct ServerSnapshot {
    pub stats: Statistics,
    pub tubes: Vec<TubeSnapshot>,
}

pub struct TubeSnapshot {
    pub name: String,
    pub stats: Result<TubeStatistics, String>,
}

#[derive(Debug)]
pub struct SnapshotError {
    summary: &'static str,
    details: String,
}

impl SnapshotError {
    pub fn summary(&self) -> &'static str {
        self.summary
    }

    pub fn details(&self) -> &str {
        &self.details
    }
}

pub fn snapshot(address: &str) -> Result<ServerSnapshot, SnapshotError> {
    let runtime = runtime().map_err(|details| SnapshotError {
        summary: "Could not start a network request",
        details,
    })?;
    let result = runtime.block_on(async {
        tokio::time::timeout(REQUEST_TIMEOUT, fetch_snapshot(address))
            .await
            .map_err(|_| SnapshotError {
                summary: "Request timed out",
                details: format!(
                    "Server did not respond within {} seconds.",
                    REQUEST_TIMEOUT.as_secs()
                ),
            })?
    });
    runtime.shutdown_background();
    result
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

pub fn peek(address: &str, tube: &str, queue: JobQueue) -> Result<Option<JobDetails>, String> {
    if !valid_tube_name(tube) {
        return Err("The server returned an invalid tube name.".to_string());
    }

    run_request(async {
        let mut connection = payload_connection(address).await?;
        let reply = job_command(&mut connection, &format!("use {tube}")).await?;
        if reply != format!("USING {tube}") {
            return Err(format!("Could not select tube. Server replied: {reply}"));
        }
        let Some(job) = read_job(&mut connection, &format!("peek-{}", queue.name()))
            .await
            .map_err(|error| format!("Could not peek at a {} job: {error}", queue.name()))?
        else {
            return Ok(None);
        };
        let stats = read_job_stats(&mut connection, job.id)
            .await?
            .filter(|stats| stats.id == job.id && stats.tube == tube)
            .ok_or_else(|| format!("Job #{} is no longer available in “{tube}”.", job.id))?;
        Ok(Some(JobDetails {
            stats,
            payload: job.payload,
        }))
    })
}

pub struct Job {
    pub id: u64,
    pub payload: Payload,
}

pub struct JobDetails {
    pub stats: JobStatistics,
    pub payload: Payload,
}

pub fn lookup_job(address: &str, id: u64) -> Result<Option<JobDetails>, String> {
    run_request(async {
        let mut connection = payload_connection(address).await?;
        let job = read_job(&mut connection, &format!("peek {id}"))
            .await
            .map_err(|error| format!("Could not read job payload: {error}"))?;
        let Some(job) = job else {
            return Ok(None);
        };
        // The job can be deleted between peek and stats-job.
        Ok(read_job_stats(&mut connection, id)
            .await?
            .map(|stats| JobDetails {
                stats,
                payload: job.payload,
            }))
    })
}

#[cfg(test)]
fn job_stats(address: &str, id: u64) -> Result<Option<JobStatistics>, String> {
    run_request(async {
        let mut connection = payload_connection(address).await?;
        read_job_stats(&mut connection, id).await
    })
}

async fn read_job_stats(
    connection: &mut BufReader<TcpStream>,
    id: u64,
) -> Result<Option<JobStatistics>, String> {
    let reply = job_command(connection, &format!("stats-job {id}")).await?;
    if reply == "NOT_FOUND" {
        return Ok(None);
    }
    let length = reply
        .strip_prefix("OK ")
        .and_then(|length| length.parse().ok())
        .ok_or_else(|| format!("Could not read job stats. Server replied: {reply}"))?;
    let body = read_job_body(connection, length).await?;
    serde_yaml::from_slice(&body)
        .map(Some)
        .map_err(|error| format!("Could not read job stats: {error}"))
}

async fn payload_connection(address: &str) -> Result<BufReader<TcpStream>, String> {
    TcpStream::connect(address)
        .await
        .map(BufReader::new)
        .map_err(|error| format!("Could not connect: {error}"))
}

async fn job_command(
    connection: &mut BufReader<TcpStream>,
    command: &str,
) -> Result<String, String> {
    connection
        .write_all(format!("{command}\r\n").as_bytes())
        .await
        .map_err(|error| error.to_string())?;
    let mut reply = String::new();
    // Protocol headers contain status, numeric fields, or a tube of at most 200 bytes.
    connection
        .take(512)
        .read_line(&mut reply)
        .await
        .map_err(|error| error.to_string())?;
    let Some(length) = reply.strip_suffix("\r\n").map(str::len) else {
        return Err("The server sent an incomplete or invalid reply.".into());
    };
    reply.truncate(length);
    Ok(reply)
}

async fn read_job(
    connection: &mut BufReader<TcpStream>,
    command: &str,
) -> Result<Option<Job>, String> {
    let reply = job_command(connection, command).await?;
    if reply == "NOT_FOUND" {
        return Ok(None);
    }
    read_job_reply(connection, &reply, "FOUND").await.map(Some)
}

async fn read_job_reply(
    connection: &mut BufReader<TcpStream>,
    reply: &str,
    expected: &str,
) -> Result<Job, String> {
    let mut fields = reply.split(' ');
    let (Some(status), Some(id), Some(length), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(format!("Server replied: {reply}"));
    };
    if status != expected {
        return Err(format!("Server replied: {reply}"));
    }
    let id = id
        .parse()
        .map_err(|_| format!("Invalid job ID in server reply: {reply}"))?;
    let length = length
        .parse()
        .map_err(|_| format!("Invalid payload length in server reply: {reply}"))?;
    let bytes = read_job_body(connection, length).await?;
    Ok(Job {
        id,
        payload: Payload::new(bytes),
    })
}

async fn read_job_body(
    connection: &mut BufReader<TcpStream>,
    length: u64,
) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let read = connection
        .take(length)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| error.to_string())? as u64;
    let mut end = [0; 2];
    if read != length || connection.read_exact(&mut end).await.is_err() || end != *b"\r\n" {
        return Err("The server sent an incomplete or invalid job body.".into());
    }
    Ok(bytes)
}

pub fn valid_tube_name(name: &str) -> bool {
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
                "Sent job #{} to tube “{tube}”.",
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
    connection: std::net::TcpStream,
    pub job: Arc<JobDetails>,
    pub expires_at: Instant,
}

pub fn consume(address: &str, tube: String) -> Result<Option<Reservation>, String> {
    if !valid_tube_name(&tube) {
        return Err("Enter a valid tube name.".into());
    }
    let runtime = runtime()?;
    let result = runtime.block_on(bounded(async {
        let mut connection = payload_connection(address).await?;
        if tube != "default" {
            for (command, expected) in [
                (format!("watch {tube}"), "WATCHING 2"),
                ("ignore default".into(), "WATCHING 1"),
            ] {
                let reply = job_command(&mut connection, &command).await?;
                if reply != expected {
                    return Err(format!("Server replied: {reply}"));
                }
            }
        }
        let reply = job_command(&mut connection, "reserve-with-timeout 0").await?;
        if reply == "TIMED_OUT" {
            return Ok(None);
        }
        let reservation_received_at = Instant::now();
        let job = read_job_reply(&mut connection, &reply, "RESERVED").await?;
        let stats = read_job_stats(&mut connection, job.id)
            .await?
            .ok_or_else(|| format!("Reserved job #{} was not found.", job.id))?;
        let expires_at =
            reservation_received_at + Duration::from_secs(u64::from(stats.time_to_run));
        // Keep the owning socket nonblocking so the worker can detect closure while idle.
        let connection = connection
            .into_inner()
            .into_std()
            .map_err(|error| error.to_string())?;
        Ok(Some(Reservation {
            connection,
            job: Arc::new(JobDetails {
                stats,
                payload: job.payload,
            }),
            expires_at,
        }))
    }));
    runtime.shutdown_background();
    result
}

impl Reservation {
    pub fn is_connected(&self) -> bool {
        match self.connection.peek(&mut [0]) {
            Ok(count) => count > 0,
            Err(error) => matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ),
        }
    }

    pub fn defer(self, delay: u32) -> Result<String, String> {
        let id = self.job.stats.id;
        let command = format!("release {id} {} {delay}", self.job.stats.priority);
        self.finish(command, "RELEASED")?;
        if delay == 0 {
            Ok(format!("Released job #{id}."))
        } else {
            Ok(format!("Delayed job #{id} for {delay} seconds."))
        }
    }

    pub fn cancel(self) -> Result<String, String> {
        let id = self.job.stats.id;
        self.finish(format!("delete {id}"), "DELETED")?;
        Ok(format!("Deleted job #{id}."))
    }

    pub fn bury(self) -> Result<String, String> {
        let id = self.job.stats.id;
        let command = format!("bury {id} {}", self.job.stats.priority);
        self.finish(command, "BURIED")?;
        Ok(format!("Buried job #{id}."))
    }

    fn finish(self, command: String, expected: &str) -> Result<(), String> {
        run_action(async {
            let stream = TcpStream::from_std(self.connection).map_err(|error| error.to_string())?;
            let mut connection = BufReader::new(stream);
            // Confirm this connection still owns the reservation before changing it.
            let reply = bounded(job_command(
                &mut connection,
                &format!("touch {}", self.job.stats.id),
            ))
            .await?;
            if reply != "TOUCHED" {
                return Err(format!("Server replied: {reply}"));
            }
            mutation(async {
                match job_command(&mut connection, &command).await {
                    Ok(reply) if reply == expected => Ok(reply),
                    Ok(reply) => Err(BeanstalkError::UnexpectedResponse(command, reply)),
                    Err(error) => Err(BeanstalkError::CommunicationError(error)),
                }
            })
            .await?;
            Ok(())
        })
    }
}

pub fn delete_queued(address: &str, tube: &str, id: u64) -> Result<String, String> {
    run_action(async {
        let client = bounded(connect(address)).await?;
        let stats = bounded(async {
            client
                .stats_job(id)
                .await
                .map_err(|error| error.to_string())
        })
        .await?;
        if stats.tube != tube || !matches!(stats.state.as_str(), "ready" | "delayed" | "buried") {
            return Err(format!("Job #{id} is no longer queued in {tube}."));
        }
        mutation(client.delete(id)).await?;
        Ok(format!("Deleted job #{id}."))
    })
}

pub fn make_ready(address: &str, id: u64) -> Result<String, String> {
    run_action(async {
        let client = bounded(connect(address)).await?;
        mutation(client.kick_job(id)).await?;
        Ok(format!("Job #{id} was made ready."))
    })
}

pub fn make_jobs_ready(address: &str, tube: &str, limit: u32) -> Result<u32, String> {
    if !valid_tube_name(tube) {
        return Err("Enter a valid tube name.".into());
    }
    if limit == 0 {
        return Err("Enter a positive maximum job count.".into());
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
        let reply = mutation(client.kick(u64::from(limit))).await?;
        reply
            .trim_end()
            .strip_prefix("KICKED ")
            .and_then(|count| count.parse::<u32>().ok())
            .filter(|count| *count <= limit)
            .ok_or_else(|| "Outcome unknown. Check the queue before retrying.".into())
    })
}

pub fn tube_is_paused(address: &str, tube: &str) -> bool {
    run_request(async {
        let client = connect(address).await?;
        client
            .stats_tube(&tube.to_owned())
            .await
            .map(|stats| stats.pause_time_left > 0)
            .map_err(|error| error.to_string())
    })
    .unwrap_or(false)
}

pub fn pause_tube(address: &str, tube: &str, seconds: u32) -> Result<(), String> {
    if !valid_tube_name(tube) {
        return Err("Enter a valid tube name.".into());
    }

    run_action(async {
        let client = bounded(connect(address)).await?;
        mutation(client.pause_tube(tube, seconds)).await?;
        Ok(())
    })
}

async fn reserve_job_by_id(
    address: &str,
    id: u64,
    eligible: impl FnOnce(&JobStatistics) -> bool,
) -> Result<(BufReader<TcpStream>, u32), String> {
    bounded(async {
        let mut connection = payload_connection(address).await?;
        if !read_job_stats(&mut connection, id)
            .await?
            .as_ref()
            .is_some_and(eligible)
        {
            return Err(format!("Job #{id} is no longer eligible for this action."));
        }

        let reply = job_command(&mut connection, &format!("reserve-job {id}")).await?;
        let bytes = reply
            .strip_prefix(&format!("RESERVED {id} "))
            .and_then(|length| length.parse::<u64>().ok())
            .and_then(|length| length.checked_add(2))
            .ok_or_else(|| match reply.as_str() {
                "NOT_FOUND" => {
                    format!("Job #{id} could not be reserved. Its state may have changed.")
                }
                "UNKNOWN_COMMAND" => "This server does not support reserving a job by ID.".into(),
                other => format!("Could not reserve job #{id}. Server replied: {other}"),
            })?;
        let drained = tokio::io::copy(&mut (&mut connection).take(bytes), &mut tokio::io::sink())
            .await
            .map_err(|error| error.to_string())?;
        if drained != bytes {
            return Err("The server closed the reservation connection.".into());
        }
        let Some(stats) = read_job_stats(&mut connection, id)
            .await?
            .filter(|stats| stats.state == "reserved")
        else {
            return Err(format!("The reservation for job #{id} ended."));
        };
        Ok((connection, stats.priority))
    })
    .await
}

pub fn bury_queued(address: &str, tube: &str, id: u64) -> Result<String, String> {
    run_action(async {
        let (mut connection, priority) = reserve_job_by_id(address, id, |stats| {
            stats.tube == tube && matches!(stats.state.as_str(), "ready" | "delayed")
        })
        .await?;
        let command = format!("bury {id} {priority}");
        mutation(async {
            match job_command(&mut connection, &command).await {
                Ok(reply) if reply == "BURIED" => Ok(reply),
                Ok(reply) => Err(BeanstalkError::UnexpectedResponse(command, reply)),
                Err(error) => Err(BeanstalkError::CommunicationError(error)),
            }
        })
        .await?;
        Ok(format!("Buried job #{id}."))
    })
}

pub fn delay_job(address: &str, id: u64, delay: u32) -> Result<String, String> {
    run_action(async {
        let (mut socket, priority) =
            reserve_job_by_id(address, id, |stats| stats.state == "ready").await?;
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
    open_client(address)
        .await
        .map_err(|error| format!("Could not connect: {error}"))
}

async fn open_client(address: &str) -> io::Result<BeanstalkClient> {
    let mut channel = BeanstalkChannel::connect(&address.to_string()).await?;
    let client = channel.create_client();

    // Each operation owns its connection until the request runtime shuts down.
    tokio::spawn(async move { channel.run_channel().await });
    Ok(client)
}

async fn fetch_snapshot(address: &str) -> Result<ServerSnapshot, SnapshotError> {
    let client = open_client(address).await.map_err(|error| SnapshotError {
        summary: match error.kind() {
            io::ErrorKind::ConnectionRefused => "Connection refused",
            io::ErrorKind::TimedOut => "Connection timed out",
            io::ErrorKind::NetworkUnreachable => "Network unreachable",
            io::ErrorKind::HostUnreachable => "Host unreachable",
            _ => "Connection failed",
        },
        details: format!("Could not connect: {error}"),
    })?;
    let stats = client.stats().await.map_err(|error| SnapshotError {
        summary: "Could not load server stats",
        details: format!("Could not load server stats: {error}"),
    })?;
    let mut names = client.list_tubes().await.map_err(|error| SnapshotError {
        summary: "Could not list tubes",
        details: format!("Could not list tubes: {error}"),
    })?;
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
        let job_id = put_job(&mut producer, 0, b"hello");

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
        assert_eq!(peeked.stats.id, job_id);
        assert_eq!(peeked.payload.text(), Some("hello"));

        let looked_up = lookup_job(&endpoint, job_id).unwrap().unwrap();
        assert_eq!(looked_up.stats.id, job_id);
        assert_eq!(looked_up.stats.tube, "integration-test");
        assert_eq!(looked_up.stats.state, "ready");
        assert_eq!(looked_up.stats.priority, 0);
        assert_eq!(looked_up.payload.text(), Some("hello"));
        assert!(lookup_job(&endpoint, job_id + 1).unwrap().is_none());
        assert_eq!(job_stats(&endpoint, job_id).unwrap().unwrap().id, job_id);
        assert!(job_stats(&endpoint, job_id + 1).unwrap().is_none());

        assert_eq!(
            pause_tube(&endpoint, "missing-tube", 60).unwrap_err(),
            "Server replied: NOT_FOUND"
        );
        pause_tube(&endpoint, "integration-test", 60).unwrap();
        assert!(tube_is_paused(&endpoint, "integration-test"));
        let paused = snapshot(&endpoint).unwrap();
        let tube = paused
            .tubes
            .iter()
            .find(|tube| tube.name == "integration-test")
            .unwrap();
        assert!(tube.stats.as_ref().unwrap().pause_time_left > 0);
        let default = paused
            .tubes
            .iter()
            .find(|tube| tube.name == "default")
            .unwrap();
        assert_eq!(default.stats.as_ref().unwrap().pause_time_left, 0);
        assert!(
            consume(&endpoint, "integration-test".into())
                .unwrap()
                .is_none()
        );
        assert_eq!(
            peek(&endpoint, "integration-test", JobQueue::Ready)
                .unwrap()
                .unwrap()
                .stats
                .id,
            job_id
        );
        pause_tube(&endpoint, "integration-test", 0).unwrap();
        assert!(!tube_is_paused(&endpoint, "integration-test"));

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

        let delayed_id = put_job(&mut producer, 600, b"delayed payload");
        let buried_id = put_job(&mut producer, 0, b"buried payload");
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
            assert_eq!(job.stats.id, id);
            assert_eq!(job.payload.text(), Some(payload));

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
        let reserved_id = reserved.job.stats.id;
        assert_eq!(
            sent,
            format!("Sent job #{reserved_id} to tube “action-test”.")
        );
        assert_eq!(
            reserved.job.payload.text(),
            Some("{\"source\":\"integration\"}")
        );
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
        assert!(delete_queued(&endpoint, "wrong-tube", reserved_id).is_err());
        delete_queued(&endpoint, "action-test", reserved_id).unwrap();
        assert!(lookup_job(&endpoint, reserved_id).unwrap().is_none());

        send_message().unwrap();
        let target = peek(&endpoint, "action-test", JobQueue::Ready)
            .unwrap()
            .unwrap();
        send_message().unwrap();
        delay_job(&endpoint, target.stats.id, 60).unwrap();
        let delayed = lookup_job(&endpoint, target.stats.id).unwrap().unwrap();
        assert_eq!(delayed.stats.state, "delayed");
        assert_eq!(delayed.stats.priority, 812);
        assert_eq!(delayed.stats.delay, 60);
        assert!(delay_job(&endpoint, target.stats.id, 30).is_err());
        let other = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        assert_ne!(other.job.stats.id, target.stats.id);
        assert!(delay_job(&endpoint, other.job.stats.id, 30).is_err());
        assert!(delete_queued(&endpoint, "action-test", other.job.stats.id).is_err());
        assert!(bury_queued(&endpoint, "action-test", other.job.stats.id).is_err());
        assert!(bury_queued(&endpoint, "default", target.stats.id).is_err());
        assert_eq!(
            lookup_job(&endpoint, target.stats.id)
                .unwrap()
                .unwrap()
                .stats
                .state,
            "delayed"
        );
        bury_queued(&endpoint, "action-test", target.stats.id).unwrap();
        let buried = lookup_job(&endpoint, target.stats.id).unwrap().unwrap();
        assert_eq!(buried.stats.state, "buried");
        assert_eq!(buried.stats.priority, 812);

        let other_id = other.job.stats.id;
        other.defer(0).unwrap();
        bury_queued(&endpoint, "action-test", other_id).unwrap();
        assert_eq!(
            lookup_job(&endpoint, other_id)
                .unwrap()
                .unwrap()
                .stats
                .state,
            "buried"
        );
        delete_queued(&endpoint, "action-test", other_id).unwrap();
        delete_queued(&endpoint, "action-test", target.stats.id).unwrap();

        send_message().unwrap();
        let reserved = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        let id = reserved.job.stats.id;
        reserved.cancel().unwrap();
        assert!(lookup_job(&endpoint, id).unwrap().is_none());

        send_message().unwrap();
        let reserved = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        let id = reserved.job.stats.id;
        assert_eq!(reserved.defer(0).unwrap(), format!("Released job #{id}."));
        let released = lookup_job(&endpoint, id).unwrap().unwrap();
        assert_eq!(released.stats.state, "ready");
        assert_eq!(released.stats.priority, 812);
        let reserved = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        assert_eq!(reserved.job.stats.id, id);
        reserved.bury().unwrap();
        let buried = lookup_job(&endpoint, id).unwrap().unwrap();
        assert_eq!(buried.stats.state, "buried");
        assert_eq!(buried.stats.priority, 812);
        assert_eq!(
            peek(&endpoint, "action-test", JobQueue::Buried)
                .unwrap()
                .unwrap()
                .stats
                .id,
            id
        );
        assert!(consume(&endpoint, "action-test".into()).unwrap().is_none());
        make_ready(&endpoint, id).unwrap();
        assert_eq!(
            lookup_job(&endpoint, id).unwrap().unwrap().stats.state,
            "ready"
        );
        delete_queued(&endpoint, "action-test", id).unwrap();

        send_message().unwrap();
        let reserved = consume(&endpoint, "action-test".into()).unwrap().unwrap();
        let buried_id = reserved.job.stats.id;
        reserved.bury().unwrap();
        producer
            .get_mut()
            .write_all(b"use action-test\r\n")
            .unwrap();
        assert_eq!(read_reply(&mut producer), "USING action-test\r\n");
        let delayed_id = put_job(&mut producer, 300, b"delayed");
        assert_eq!(make_jobs_ready(&endpoint, "action-test", 2).unwrap(), 1);
        assert_eq!(
            lookup_job(&endpoint, buried_id)
                .unwrap()
                .unwrap()
                .stats
                .state,
            "ready"
        );
        assert_eq!(
            lookup_job(&endpoint, delayed_id)
                .unwrap()
                .unwrap()
                .stats
                .state,
            "delayed"
        );
        assert_eq!(make_jobs_ready(&endpoint, "action-test", 1).unwrap(), 1);
        assert_eq!(make_jobs_ready(&endpoint, "action-test", 1).unwrap(), 0);

        producer
            .get_mut()
            .write_all(b"use payload-test\r\n")
            .unwrap();
        assert_eq!(read_reply(&mut producer), "USING payload-test\r\n");
        for bytes in [
            b"".as_slice(),
            b" \t\r\n",
            b"  line\r\n\t\r\n",
            b"\x00\xff\r\n ",
        ] {
            let id = put_job(&mut producer, 0, bytes);
            let job = peek(&endpoint, "payload-test", JobQueue::Ready)
                .unwrap()
                .unwrap();
            assert_eq!(job.stats.id, id);
            assert_eq!(job.payload.as_bytes(), bytes);
            let job = lookup_job(&endpoint, id).unwrap().unwrap();
            assert_eq!(job.stats.state, "ready");
            assert_eq!(job.payload.as_bytes(), bytes);
            let reserved = consume(&endpoint, "payload-test".into()).unwrap().unwrap();
            assert_eq!(reserved.job.stats.id, id);
            assert_eq!(reserved.job.payload.as_bytes(), bytes);
            reserved.cancel().unwrap();
        }

        verify_send_with_missing_reply(address);
    }

    fn verify_send_with_missing_reply(address: std::net::SocketAddr) {
        use std::io::Read;

        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        proxy.set_nonblocking(true).unwrap();
        let proxy_address = proxy.local_addr().unwrap().to_string();
        let payload = b"accepted before the reply was lost";
        let id = thread::scope(|scope| {
            let relay = scope.spawn(|| {
                let deadline = Instant::now() + REQUEST_TIMEOUT;
                let client = loop {
                    match proxy.accept() {
                        Ok((client, _)) => break client,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Err(error) => panic!("Client did not connect to the test proxy: {error}"),
                    }
                };
                client.set_nonblocking(false).unwrap();
                client.set_read_timeout(Some(REQUEST_TIMEOUT * 2)).unwrap();
                let server = TcpStream::connect(address).unwrap();
                server.set_read_timeout(Some(REQUEST_TIMEOUT)).unwrap();
                let mut client = BufReader::new(client);
                let mut server = BufReader::new(server);
                let select = read_reply(&mut client);
                assert_eq!(select, "use missing-reply-test\r\n");
                server.get_mut().write_all(select.as_bytes()).unwrap();
                let reply = read_reply(&mut server);
                assert_eq!(reply, "USING missing-reply-test\r\n");
                client.get_mut().write_all(reply.as_bytes()).unwrap();

                let header = read_reply(&mut client);
                assert_eq!(header, format!("put 812 0 60 {}\r\n", payload.len()));
                let mut body = vec![0; payload.len() + 2];
                client.read_exact(&mut body).unwrap();
                assert_eq!(&body[..payload.len()], payload);
                server.get_mut().write_all(header.as_bytes()).unwrap();
                server.get_mut().write_all(&body).unwrap();
                let reply = read_reply(&mut server);
                let id = reply
                    .trim_end()
                    .strip_prefix("INSERTED ")
                    .unwrap()
                    .parse()
                    .unwrap();

                // Keep the client socket open so it times out waiting for INSERTED.
                assert_eq!(
                    client.read(&mut [0]).unwrap(),
                    0,
                    "client retried the write"
                );
                id
            });
            let result = send(
                &proxy_address,
                "missing-reply-test",
                String::from_utf8(payload.to_vec()).unwrap(),
                SendOptions {
                    priority: 812,
                    delay: 0,
                    time_to_run: 60,
                },
            );
            assert_eq!(
                result.unwrap_err(),
                "Outcome unknown. Check the job or queue before retrying."
            );
            relay.join().unwrap()
        });

        assert!(
            matches!(proxy.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        );
        let endpoint = address.to_string();
        let job = lookup_job(&endpoint, id).unwrap().unwrap();
        assert_eq!(job.stats.state, "ready");
        assert_eq!(job.payload.as_bytes(), payload);
        let snapshot = snapshot(&endpoint).unwrap();
        let tube = snapshot
            .tubes
            .iter()
            .find(|tube| tube.name == "missing-reply-test")
            .unwrap();
        assert_eq!(tube.stats.as_ref().unwrap().total_jobs, 1);
    }

    fn put_job(producer: &mut BufReader<TcpStream>, delay: u32, payload: &[u8]) -> u64 {
        let stream = producer.get_mut();
        write!(stream, "put 0 {delay} 60 {}\r\n", payload.len()).unwrap();
        stream.write_all(payload).unwrap();
        stream.write_all(b"\r\n").unwrap();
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
        let error = result.err().expect("a stalled request should fail");
        assert_eq!(error.summary(), "Request timed out");
        assert!(error.details().contains("did not respond"));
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
        let error = result.err().expect("a refused connection should fail");
        assert_eq!(error.summary(), "Connection refused");
        assert!(error.details().starts_with("Could not connect"));
        let lookup = lookup_job(&address.to_string(), 42);
        assert!(matches!(lookup, Err(message) if message.starts_with("Could not connect")));
    }
}
