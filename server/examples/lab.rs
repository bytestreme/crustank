use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

#[tokio::main]
async fn main() {
    let listener = TcpListener::bind("127.0.0.1:4000").await.unwrap();
    println!("listening on {}", listener.local_addr().unwrap());

    loop {
        let (stream, address) = listener.accept().await.unwrap();
        println!("accepted {address}");
        tokio::spawn(echo(stream));
    }
}

async fn echo(mut stream: TcpStream) {
    let mut buffer = [0u8; 1024];

    loop {
        let count = match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        if stream.write_all(&buffer[..count]).await.is_err() {
            break;
        }
    }

    println!("closed");
}
