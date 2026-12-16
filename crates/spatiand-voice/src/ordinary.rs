//! Ordinary words, to tell a coined name from.
//!
//! The glossary (`glossary.rs`) gathers names by itself -- from a repository, from window titles
//! -- and must keep "Spatiand" and "SpatiQuill" while leaving "window" and "release" alone; and
//! putting a phrase right (`words.rs`) must never turn a word that *is* a word into a name on
//! its spelling alone ("spatial" is not "Spatiand", "Linus" is not "Linux"). Both ask here.
//!
//! **English** is SCOWL's American list (73 000 words, names of people and places among them)
//! as a Bloom filter of 128 KB, `data/ordinary-en.bloom`, made by `tools/gen-ordinary-words.py`:
//! about one coined word in 300 is taken for an ordinary one, which costs a name not gathered by
//! itself and nothing else. **Indonesian** is a few hundred of the commonest words, written
//! here by hand, with the usual endings taken off: no word list of it under a licence this
//! project can carry was at hand (2026-12-16). What that misses is an Indonesian word in a
//! window's title gathered as a name, which then sits in the glossary unused.

const BLOOM: &[u8] = include_bytes!("../data/ordinary-en.bloom");
const HASHES: u64 = 7;

/// Whether `word` is an ordinary English or Indonesian word (or a name everyone knows), in any
/// capitals. Not letters only (`v2`, `x86`): not ordinary.
pub fn is_ordinary(word: &str) -> bool {
    let w = word.to_lowercase();
    if w.is_empty() || !w.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    if w.len() < 3 {
        return true;
    }
    english(&w) || indonesian(&w) || plural_or_tense(&w)
}

fn english(w: &str) -> bool {
    let bits = (BLOOM.len() * 8) as u64;
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in w.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    let (a, b) = (h & 0xFFFF_FFFF, (h >> 32) | 1);
    (0..HASHES).all(|i| {
        let at = (a + i * b) % bits;
        BLOOM[(at / 8) as usize] & (1 << (at % 8)) != 0
    })
}

/// The list has most plurals and tenses, not all.
fn plural_or_tense(w: &str) -> bool {
    for ending in ["s", "es", "ed", "d", "ing", "ly"] {
        if let Some(stem) = w.strip_suffix(ending) {
            if stem.len() >= 4 && english(stem) {
                return true;
            }
        }
    }
    false
}

fn indonesian(w: &str) -> bool {
    if INDONESIAN.binary_search(&w).is_ok() {
        return true;
    }
    for ending in ["nya", "lah", "kah", "kan", "an", "i", "ku", "mu"] {
        if let Some(stem) = w.strip_suffix(ending) {
            if stem.len() >= 3 && INDONESIAN.binary_search(&stem).is_ok() {
                return true;
            }
        }
    }
    for beginning in ["meng", "meny", "mem", "men", "me", "ber", "ter", "di", "ke", "se", "peng", "pem", "pen", "pe"] {
        if let Some(stem) = w.strip_prefix(beginning) {
            if stem.len() >= 3 && INDONESIAN.binary_search(&stem).is_ok() {
                return true;
            }
        }
    }
    false
}

/// Sorted, for the search.
const INDONESIAN: &[&str] = &[
    "ada", "adalah", "agak", "agar", "air", "ajar", "akan", "akhir", "aku", "alam", "alamat", "alat", "aman", "ambil", "anak", "anda",
    "aneh", "angka", "antara", "apa", "apakah", "apalagi", "arah", "arti", "asal", "atas", "atau", "atur", "awal", "ayah", "ayo",
    "baca", "bagaimana", "bagi", "bagian", "bagus", "bahasa", "bahkan", "bahwa", "baik", "baju", "bakal", "balas", "balik", "bantu",
    "banyak", "barang", "baru", "batas", "bawa", "bawah", "bayar", "beberapa", "beda", "begini", "begitu", "belajar", "belakang",
    "beli", "belum", "benar", "bentuk", "berapa", "berat", "beri", "berita", "besar", "besok", "betul", "biar", "biasa", "bicara",
    "bikin", "bila", "bilang", "bisa", "boleh", "buah", "buat", "buka", "bukan", "buku", "bulan", "bunyi", "buruk", "butuh", "cara",
    "cari", "catat", "cek", "cepat", "cerita", "coba", "cocok", "contoh", "cukup", "cuma", "daftar", "dalam", "dan", "dapat", "dari",
    "daripada", "dasar", "datang", "dekat", "demikian", "dengan", "dengar", "depan", "desa", "dia", "diam", "diri", "dua", "duduk",
    "dulu", "dunia", "empat", "enak", "enam", "entah", "gagal", "gambar", "ganti", "gelap", "gerak", "gimana", "guna", "habis", "hal",
    "halaman", "hanya", "hapus", "harap", "harga", "hari", "harus", "hasil", "hati", "hidup", "hilang", "hingga", "hitam", "hitung",
    "hubung", "hujan", "huruf", "ia", "ibu", "ikut", "ilmu", "ingat", "ingin", "ini", "isi", "itu", "iya", "jadi", "jaga", "jalan",
    "jam", "jangan", "jarak", "jari", "jatuh", "jauh", "jawab", "jelas", "jelek", "jendela", "jika", "jual", "juga", "jumlah", "justru",
    "kabar", "kadang", "kalau", "kali", "kalian", "kalimat", "kamar", "kami", "kamu", "kanan", "kantor", "kapan", "karena", "kartu",
    "kasih", "kata", "kaya", "kayak", "kecil", "kedua", "keluar", "kemarin", "kembali", "kemudian", "kena", "kenal", "kenapa", "kepada",
    "kepala", "keras", "kerja", "kertas", "ketik", "ketika", "kira", "kiri", "kirim", "kita", "kok", "kota", "kuat", "kunci", "kurang",
    "lagi", "lagu", "lain", "laki", "lalu", "lama", "lambat", "lampu", "langsung", "lanjut", "lapar", "layar", "lebih", "lewat",
    "lihat", "lima", "luar", "lucu", "lupa", "maaf", "macam", "mahal", "main", "maju", "makan", "makin", "maksud", "malah", "malam",
    "mana", "mari", "masa", "masalah", "masih", "masuk", "mata", "mati", "mau", "merah", "mereka", "meski", "milik", "minggu", "minta",
    "minum", "mirip", "misal", "mobil", "mohon", "muda", "mudah", "muka", "mulai", "mundur", "mungkin", "murah", "naik", "nama",
    "nanti", "negara", "nggak", "nilai", "nomor", "nyala", "nyata", "obat", "oke", "oleh", "orang", "pada", "padahal", "pagi", "pakai",
    "paling", "panas", "pandang", "panjang", "papan", "para", "pasang", "pasar", "pasti", "pendek", "penting", "penuh", "perlu",
    "pernah", "pertama", "pesan", "pikir", "pilih", "pindah", "pintu", "pisah", "pokok", "pula", "pulang", "punya", "pusat", "putar",
    "putih", "putus", "rapat", "rasa", "ribu", "ringan", "rumah", "rusak", "saat", "sabar", "sadar", "saja", "sakit", "salah", "sama",
    "sambil", "sambung", "sampai", "samping", "sana", "sangat", "satu", "saya", "sebab", "sebelum", "sebentar", "sebuah", "sedang",
    "sedikit", "segera", "sejak", "sekali", "sekarang", "sekitar", "selalu", "selama", "selesai", "seluruh", "semoga", "semua",
    "sendiri", "sepatu", "seperti", "sering", "serta", "sesuai", "sesudah", "setelah", "setiap", "siang", "siap", "siapa", "simpan",
    "sini", "situ", "soal", "sore", "suara", "suatu", "sudah", "suka", "sulit", "supaya", "surat", "susah", "tadi", "tahu", "tahun",
    "takut", "tambah", "tampil", "tanda", "tangan", "tanggal", "tanpa", "tanya", "tapi", "tarik", "taruh", "tekan", "teman", "tempat",
    "tengah", "tentang", "tentu", "tepat", "terima", "terlalu", "terus", "tetap", "tetapi", "tiap", "tiba", "tidak", "tidur", "tiga",
    "tinggal", "tinggi", "tolong", "tombol", "tugas", "tuju", "tujuh", "tukar", "tulis", "tunggu", "tunjuk", "turun", "tutup", "uang",
    "ubah", "ukur", "ulang", "umum", "untuk", "urus", "usaha", "utama", "waktu", "walau", "warna", "yaitu", "yakin", "yang",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_indonesian_list_is_sorted_for_its_search() {
        assert!(INDONESIAN.windows(2).all(|w| w[0] < w[1]), "{:?}", INDONESIAN.windows(2).find(|w| w[0] >= w[1]));
    }

    #[test]
    fn words_are_ordinary_and_coined_names_are_not() {
        for word in ["spatial", "Passion", "window", "release", "Linus", "shelf", "terus", "dibuka", "halamannya", "restarted", "is"] {
            assert!(is_ordinary(word), "{word}");
        }
        for name in ["Spatiand", "SpatiQuill", "spatipal", "hemera", "Wayland", "sepatian", "spacipel", "x86", "deepmagpie"] {
            assert!(!is_ordinary(name), "{name}");
        }
    }
}
