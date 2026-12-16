const ETHERNET: usize = 14;
const IPV4: [u8; 2] = [0x08, 0x00];
const TCP: u8 = 6;
const UDP: u8 = 17;
const FRAGMENT_OFFSET: u16 = 0x1fff;

pub trait Frame {
    fn read<const N: usize>(&self, at: usize) -> Option<[u8; N]>;
}

#[inline(always)]
pub fn sender_to(port: u16, frame: &impl Frame) -> Option<u32> {
    if frame.read(12)? != IPV4 {
        return None;
    }
    let [first] = frame.read(ETHERNET)?;
    let header = usize::from(first & 0x0f) * 4;
    let [protocol] = frame.read(ETHERNET + 9)?;
    if protocol != TCP && protocol != UDP {
        return None;
    }
    let is_first_fragment = u16::from_be_bytes(frame.read(ETHERNET + 6)?) & FRAGMENT_OFFSET == 0;
    if is_first_fragment && u16::from_be_bytes(frame.read(ETHERNET + header + 2)?) != port {
        return None;
    }
    Some(u32::from_be_bytes(frame.read(ETHERNET + 12)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Frame for Vec<u8> {
        fn read<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
            self.get(at..at + N)?.try_into().ok()
        }
    }

    const SENDER: u32 = 0x0a4d_0003;

    fn frame(protocol: u8, options: usize, port: u16) -> Vec<u8> {
        let mut frame = vec![0; ETHERNET];
        frame[12..14].copy_from_slice(&IPV4);
        let mut header = vec![0; 20 + options];
        header[0] = 0x40 | (header.len() / 4) as u8;
        header[9] = protocol;
        header[12..16].copy_from_slice(&SENDER.to_be_bytes());
        frame.extend(header);
        frame.extend(40000u16.to_be_bytes());
        frame.extend(port.to_be_bytes());
        frame
    }

    #[test]
    fn sender_is_read_from_tcp_and_udp() {
        assert_eq!(sender_to(3000, &frame(TCP, 0, 3000)), Some(SENDER));
        assert_eq!(sender_to(3000, &frame(UDP, 0, 3000)), Some(SENDER));
    }

    #[test]
    fn header_with_options_is_understood() {
        assert_eq!(sender_to(3000, &frame(TCP, 12, 3000)), Some(SENDER));
    }

    #[test]
    fn other_ports_and_protocols_are_left_alone() {
        assert_eq!(sender_to(3000, &frame(TCP, 0, 22)), None);
        assert_eq!(sender_to(3000, &frame(1, 0, 3000)), None);
        let mut ipv6 = frame(TCP, 0, 3000);
        ipv6[12..14].copy_from_slice(&[0x86, 0xdd]);
        assert_eq!(sender_to(3000, &ipv6), None);
    }

    #[test]
    fn later_fragments_count_although_they_have_no_port() {
        let mut fragment = frame(UDP, 0, 9);
        fragment[ETHERNET + 7] = 1;

        assert_eq!(sender_to(3000, &fragment), Some(SENDER));
    }

    #[test]
    fn cut_frame_is_left_alone() {
        let whole = frame(UDP, 0, 3000);

        for length in 0..whole.len() {
            assert_eq!(sender_to(3000, &whole[..length].to_vec()), None);
        }
    }
}
