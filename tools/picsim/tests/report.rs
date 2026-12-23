//! The report of `basil-sim` on a PIC16: `tx`, `spi`, `i2c`, `pins`, `led` and `oled` lines, as on the PIC18.
use std::{path::PathBuf, process::Command};

/// PIC16F1xxx code that writes registers and waits (MOVLB, MOVLW, MOVWF, NOP; DS40002343F ch.41).
struct Code<'a> {
    dev: &'a devdesc::Device,
    words: Vec<u16>,
}
impl Code<'_> {
    fn set(&mut self, name: &str, v: u8) {
        let a = self.dev.find_sfr(name).unwrap_or_else(|| panic!("no {name}")).addr as u16;
        self.words.extend([0x0140 | a >> 7, 0x3000 | u16::from(v), 0x0080 | a & 0x7F]);
    }
    fn wait(&mut self, cycles: usize) {
        self.words.extend(std::iter::repeat_n(0, cycles));
    }
}

fn hex(words: &[u16]) -> String {
    let mut out = String::new();
    for (n, w) in words.chunks(8).enumerate() {
        let at = (n * 16) as u16;
        let mut b = vec![w.len() as u8 * 2, (at >> 8) as u8, at as u8, 0];
        b.extend(w.iter().flat_map(|w| w.to_le_bytes()));
        let sum = b.iter().fold(0u8, |s, x| s.wrapping_add(*x));
        out += &format!(":{}{:02X}\n", b.iter().map(|x| format!("{x:02X}")).collect::<String>(), sum.wrapping_neg());
    }
    out + ":00000001FF\n"
}

#[test]
fn the_report_of_a_pic16_shows_its_buses_pins_and_board() {
    let dev = devdesc::Device::load(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../devices/16F17146.toml")).unwrap();
    let mut c = Code { dev: &dev, words: Vec::new() };
    c.set("ANSELC", 0);
    c.set("TRISC", 0xDE); // RC0 (the LED) and RC5 (TX1) are outputs
    c.set("LATC", 1);
    c.set("RC5PPS", 0x13); // TX1
    c.set("BAUD1CON", 0x08); // BRG16
    c.set("SP1BRGL", 1); // 2 cycles a bit
    c.set("TX1STA", 0x24);
    c.set("RC1STA", 0x80);
    c.set("TX1REG", b'U');
    c.wait(30);
    // SPI host on MSSP2, I2C host on MSSP1, with the display's pins
    c.set("SSP2CON1", 0x20);
    c.set("SSP2BUF", 0x9F);
    c.wait(10);
    c.set("SSP1CLKPPS", 0x13); // RC3
    c.set("SSP1DATPPS", 0x14); // RC4
    c.set("RC3PPS", 0x1B); // SCL1
    c.set("RC4PPS", 0x1C); // SDA1
    c.set("SSP1ADD", 9);
    c.set("SSP1CON1", 0x28);
    for bytes in [&[0xA0, 0x07][..], &[0x78, 0x00, 0xAF], &[0xA6]] {
        c.set("SSP1CON2", 1);
        c.wait(20);
        for &b in bytes {
            c.set("SSP1BUF", b);
            c.wait(120);
        }
        c.set("SSP1CON2", 4);
        c.wait(30);
    }
    let end = c.words.len() as u16;
    c.words.push(0x2800 | end); // GOTO itself

    let dir = std::env::temp_dir().join(format!("picsim-report-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.hex"), hex(&c.words)).unwrap();
    std::fs::write(
        dir.join("p.toml"),
        "[[spi]]\nport = 2\ndata = [0xEF]\n[[i2c]]\naddress = 0x50\n[[led]]\npin = \"RC0\"\nname = \"RUN\"\n[[oled]]\nbus = \"i2c1\"\nscl = \"RC3\"\nsda = \"RC4\"\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_basil-sim"))
        .arg(dir.join("p.hex"))
        .args(["--device", "16F17146", "--max-cycles", "3000", "--dump", "SSP2BUF", "--stim"])
        .arg(dir.join("p.toml"))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&out.stdout);
    let line = |start: &str| text.lines().find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no {start:?} in\n{text}\n{}", String::from_utf8_lossy(&out.stderr)));
    assert_eq!(line("SSP2BUF"), "SSP2BUF = 239  (EF)", "the device of the stimulus file answers");
    assert_eq!(line("tx1:"), "tx1: U");
    assert_eq!(line("spi2:"), "spi2: 9F");
    assert_eq!(line("i2c1:"), "i2c1: S 50W 07 P S 3CW 00 AF P S 53W! P");
    // idle high, then 55h: every bit another level, the Start bit first
    let pins: Vec<_> = line("pins:").split(' ').skip(1).map(|p| p.split_once('@').unwrap()).collect();
    let levels: Vec<_> = pins.iter().map(|p| p.0).collect();
    assert_eq!(levels, ["RC5=1", "RC5=0", "RC5=1", "RC5=0", "RC5=1", "RC5=0", "RC5=1", "RC5=0", "RC5=1", "RC5=0", "RC5=1"]);
    let at: Vec<u64> = pins[1..].iter().map(|p| p.1.parse().unwrap()).collect();
    assert!(at.windows(2).all(|w| w[1] - w[0] == 8), "2 cycles, 8 periods of Fosc, a bit: {at:?}");
    assert!(line("led RUN (RC0, active high): ON").contains(" 1 changes: 1@"), "{}", line("led RUN"));
    assert!(line("oled1 SSD1306").contains("0x3c on SCL RC3 SDA RC4 (I2C1): display on"), "{}", line("oled1"));
}

/// XC8 puts an array that does not fit a bank at a linear address (2000h up), so `--dump` has to read there too.
#[test]
fn dump_reads_the_linear_memory_of_a_pic16() {
    let dev = devdesc::Device::load(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../devices/16F17146.toml")).unwrap();
    let mut c = Code { dev: &dev, words: Vec::new() };
    // the last general-purpose byte of bank 0 and the first of bank 1 are neighbours in linear memory (204Fh, 2050h)
    for (a, v) in [(0x6Fu16, 0x12u16), (0xA0, 0x34)] {
        c.words.extend([0x0140 | a >> 7, 0x3000 | v, 0x0080 | a & 0x7F]);
    }
    let dir = std::env::temp_dir().join(format!("picsim-linear-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("p.hex"), hex(&c.words)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_basil-sim"))
        .arg(dir.join("p.hex"))
        .args(["--device", "16F17146", "--max-cycles", "20", "--dump", "0x204F:2,0x6F,0xA0"])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let text = String::from_utf8_lossy(&out.stdout);
    for want in ["0x204F = 13330  (12 34)", "0x6F = 18  (12)", "0xA0 = 52  (34)"] {
        assert!(text.lines().any(|l| l == want), "no {want:?} in\n{text}");
    }
}
