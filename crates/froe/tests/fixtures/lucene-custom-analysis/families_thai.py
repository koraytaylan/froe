"""Families for ThaiWordFilter over the JDK's Thai dictionary break iterator."""
import random

from make_cases import CORPUS, VERSIONS, Case, analyzer, fuzz_inputs

# Real Thai sentences (news, proverbs, everyday speech, formal text).
SENTENCES = [
    "ภาษาไทยง่ายนิดเดียว",
    "ภาษาไทย",
    "สวัสดีครับ ผมชื่อสมชาย ยินดีที่ได้รู้จัก",
    "สวัสดีค่ะ วันนี้อากาศดีมาก",
    "ประเทศไทยมีประชากรประมาณหกสิบเก้าล้านคน",
    "กรุงเทพมหานครเป็นเมืองหลวงของประเทศไทย",
    "กรุงเทพมหานคร อมรรัตนโกสินทร์ มหินทรายุธยา มหาดิลกภพ นพรัตนราชธานีบูรีรมย์",
    "ฉันกินข้าวแล้ว คุณกินข้าวหรือยัง",
    "การศึกษาเป็นรากฐานสำคัญของการพัฒนาประเทศ",
    "รัฐบาลประกาศมาตรการกระตุ้นเศรษฐกิจครั้งใหม่เมื่อวันจันทร์ที่ผ่านมา",
    "นักวิทยาศาสตร์ค้นพบดาวเคราะห์ดวงใหม่ที่อาจมีน้ำอยู่บนพื้นผิว",
    "น้ำขึ้นให้รีบตัก",
    "ช้าๆได้พร้าเล่มงาม",
    "ไม่มีใครรู้ว่าพรุ่งนี้จะเกิดอะไรขึ้น",
    "เขาไปโรงเรียนทุกวันด้วยรถเมล์สาย ๒๙",
    "ราคาน้ำมันวันนี้ลิตรละ ๓๕.๔๙ บาท",
    "โทรศัพท์มือถือรุ่นใหม่ราคา 29,900 บาท",
    "ผมชอบฟังเพลงและอ่านหนังสือในเวลาว่าง",
    "แม่ค้าขายผลไม้อยู่ที่ตลาดนัดหน้าวัด",
    "พระอาทิตย์ขึ้นทางทิศตะวันออกและตกทางทิศตะวันตก",
    "คอมพิวเตอร์เครื่องนี้ใช้ระบบปฏิบัติการลินุกซ์",
    "มหาวิทยาลัยจุฬาลงกรณ์เป็นมหาวิทยาลัยแห่งแรกของประเทศไทย",
    "ตำรวจจับกุมผู้ต้องหาได้ที่จังหวัดเชียงใหม่",
    "อาหารไทยมีรสชาติเผ็ด เปรี้ยว หวาน เค็ม",
    "ต้มยำกุ้งเป็นอาหารที่มีชื่อเสียงไปทั่วโลก",
    "เด็กๆกำลังเล่นฟุตบอลอยู่ในสนาม",
    "กรุณาปิดโทรศัพท์มือถือก่อนเข้าห้องประชุม",
    "ข้าพเจ้าขอรับรองว่าข้อความข้างต้นเป็นความจริงทุกประการ",
    "พระบาทสมเด็จพระเจ้าอยู่หัวเสด็จพระราชดำเนินไปทรงเปิดงาน",
    "ฝนตกหนักทำให้น้ำท่วมหลายพื้นที่ในภาคใต้",
    "ศูนย์อุตุนิยมวิทยาเตือนให้ประชาชนระวังพายุฤดูร้อน",
    "เศรษฐกิจไทยขยายตัวร้อยละ ๒.๕ ในไตรมาสที่ผ่านมา",
    "นายกรัฐมนตรีเดินทางไปเยือนประเทศญี่ปุ่นอย่างเป็นทางการ",
    "ความรักทำให้คนตาบอด",
    "ปลาใหญ่กินปลาเล็ก",
    "ไก่เห็นตีนงู งูเห็นนมไก่",
    "เข้าเมืองตาหลิ่วต้องหลิ่วตาตาม",
    "สิบปากว่าไม่เท่าตาเห็น",
    "รักวัวให้ผูก รักลูกให้ตี",
    "ทำดีได้ดี ทำชั่วได้ชั่ว",
    "ฯพณฯ นายกรัฐมนตรี",
    "กรุงเทพฯ เป็นเมืองที่มีรถติดมาก",
    "ฯลฯ",
    "วันที่ ๑๒ สิงหาคม พ.ศ. ๒๕๖๗",
    "ค.ศ. 2024 ตรงกับ พ.ศ. 2567",
    "เวลา ๐๙.๓๐ น.",
    "ร.ร.อนุบาล",
    "ผู้ใหญ่บ้านเรียกประชุมลูกบ้านทุกเดือน",
    "นักท่องเที่ยวชาวต่างชาติเดินทางมาเที่ยวภูเก็ตเป็นจำนวนมาก",
    "โปรแกรมเมอร์เขียนโค้ดด้วยภาษาไพธอนและจาวา",
    "อินเทอร์เน็ตความเร็วสูงเข้าถึงทุกหมู่บ้านแล้ว",
    "เครื่องบินออกจากท่าอากาศยานสุวรรณภูมิตรงเวลา",
    "ประชาธิปไตยอันมีพระมหากษัตริย์ทรงเป็นประมุข",
    "สำนักงานคณะกรรมการการเลือกตั้ง",
    "ห้ามสูบบุหรี่ในที่สาธารณะ",
    "ขอบคุณมากครับ",
    "ไม่เป็นไรค่ะ",
    "ไปไหนมา",
    "กินข้าวยัง",
    "เท่าไหร่ครับ",
    "ลดได้ไหม",
    "อร่อยมาก",
    "ห้องน้ำอยู่ที่ไหน",
    "ฉันรักเธอ",
    "เมืองไทยเมืองยิ้ม",
    "ทะเลสวยน้ำใส",
    "ช้างเป็นสัตว์ประจำชาติไทย",
    "ภูมิศาสตร์ ประวัติศาสตร์ คณิตศาสตร์ วิทยาศาสตร์",
    "พิพิธภัณฑสถานแห่งชาติ",
    "สถาบันเทคโนโลยีพระจอมเกล้าเจ้าคุณทหารลาดกระบัง",
    "โรงพยาบาลศิริราชปิยมหาราชการุณย์",
    "กระทรวงศึกษาธิการ",
    "องค์การบริหารส่วนตำบล",
    "เก้าอี้ ไม้กวาด ตู้เย็น พัดลม โต๊ะ",
    "ก็ ก่อ ก๊ก ก๋วยเตี๋ยว",
    "เกาะเกร็ด เกษตร เกียรติ เกื้อกูล",
    "ฤดูฝน ฤทธิ์ ฤๅษี ฦๅ",
    "ปรัชญา ปรารถนา ปรากฏ ปรีชา",
    "ศักดิ์สิทธิ์ ศาสนา ศิลปะ ศรัทธา",
    "อ๋อ เอ๊ะ โอ๊ย ว้าว",
    "ครั้งนี้ ครั้งหน้า ครั้งก่อน",
    "เปลี่ยนแปลง แปลกใจ เปล่าประโยชน์",
    "สมเด็จพระนางเจ้าสิริกิติ์ พระบรมราชินีนาถ",
    "นี่คือการทดสอบระบบตัดคำภาษาไทยอัตโนมัติ",
    "ตัดคำภาษาไทยด้วยพจนานุกรม",
    "ผลการแข่งขันฟุตบอลเมื่อคืนนี้ ทีมชาติไทยชนะ ๒ ต่อ ๑",
    "ดัชนีตลาดหลักทรัพย์ปิดที่ 1,402.35 จุด เพิ่มขึ้น 5.12 จุด",
    "อีเมล somchai@example.co.th หรือโทร ๐๒-๑๒๓-๔๕๖๗",
    "เว็บไซต์ https://www.example.go.th/หน้าแรก",
    "Bangkok กรุงเทพ Thailand ประเทศไทย",
    "iPhoneรุ่นใหม่ขายดีมาก",
    "ใช้Windowsหรือใช้Linuxดี",
    "COVID-19 ระบาดทั่วโลก",
    "ฉัน❤️ประเทศไทย😀",
    "สนุกมาก🎉🎉🎉",
    "ไทย日本中文한국어",
    "ภาษาลาว ພາສາລາວ ภาษาเขมร ភាសាខ្មែរ",
    "ไทย​คำ​ตัด",
    "เลข ๐๑๒๓๔๕๖๗๘๙ และ 0123456789",
    "๑๒๓ไทย๔๕๖",
    "\"คำพูด\" (วงเล็บ) [ก] {ข} <ค>",
    "ก-ข-ค ก/ข/ค ก.ข.ค ก,ข,ค",
    "ไทย!ไทย?ไทย;ไทย:",
    "ๆๆๆ ฯฯ ๏ ๚ ๛",
    "ะาำ ัิีึืุู ่้๊๋ ็์ํ๎",
    "ฺ฿ ฿100 ๛",
    "฻฼฽฾ ๜๝๿",
]

# Common words, concatenated without spaces as Thai is written.
WORDS = (
    "การ ความ ที่ และ ใน ของ ไม่ เป็น ได้ ให้ มี ว่า จะ กับ ไป มา คน นี้ แต่ จาก "
    "ก็ ซึ่ง อยู่ เพื่อ แล้ว ทำ หรือ โดย ต้อง ถึง ยัง เขา เรา ฉัน ผม คุณ ท่าน "
    "บ้าน เมือง ประเทศ รัฐบาล ประชาชน เศรษฐกิจ สังคม การเมือง วัฒนธรรม ศาสนา "
    "โรงเรียน มหาวิทยาลัย นักเรียน ครู หนังสือ ภาษา ไทย อังกฤษ จีน ญี่ปุ่น "
    "กิน ดื่ม นอน เดิน วิ่ง พูด ฟัง อ่าน เขียน ดู เห็น รู้ คิด เข้าใจ รัก ชอบ "
    "ใหญ่ เล็ก ดี เลว สวย งาม ร้อน หนาว เร็ว ช้า มาก น้อย ใหม่ เก่า สูง ต่ำ "
    "น้ำ ไฟ ลม ดิน ฟ้า ฝน ทะเล ภูเขา แม่น้ำ ต้นไม้ ดอกไม้ ข้าว ปลา ไก่ หมู "
    "วัน คืน เช้า เย็น ปี เดือน สัปดาห์ ชั่วโมง นาที วินาที เวลา ตอนนี้ "
    "หนึ่ง สอง สาม สี่ ห้า หก เจ็ด แปด เก้า สิบ ร้อย พัน หมื่น แสน ล้าน "
    "รถ เรือ เครื่องบิน ถนน สะพาน สนามบิน สถานี ตลาด ร้าน โรงพยาบาล "
    "คอมพิวเตอร์ โทรศัพท์ อินเทอร์เน็ต ข้อมูล ระบบ โปรแกรม เทคโนโลยี "
    "พัฒนา ส่งเสริม สนับสนุน ดำเนินการ ปฏิบัติ ประกาศ กำหนด พิจารณา "
    "สำคัญ จำเป็น เหมาะสม ปัจจุบัน อนาคต อดีต ประวัติศาสตร์ ธรรมชาติ "
    "แม่ พ่อ ลูก พี่ น้อง ปู่ ย่า ตา ยาย เพื่อน ครอบครัว "
    "ตา กลม ตาก ลม ตากลม มา กลับ มากลับ ไม้ ไม ไม่ ใจ ดีใจ เสียใจ "
    "ทาง ทางการ การทาง ทางด่วน ด่วน กรม กรมทาง หลวง ทางหลวง "
    "นักวิทยาศาสตร์ ผู้ว่าราชการจังหวัด คณะรัฐมนตรี สภาผู้แทนราษฎร "
    "สามารถ อาจ ควร เคย กำลัง เพิ่ง จึง เลย ด้วย อีก ทุก บาง หลาย "
).split()

CONSONANTS = [chr(c) for c in range(0x0E01, 0x0E2F)]
LEADING = ["เ", "แ", "โ", "ใ", "ไ"]
ABOVE_BELOW = ["ั", "ิ", "ี", "ึ", "ื", "ุ", "ู", "ฺ"]
TONES = ["่", "้", "๊", "๋", "็", "์", "ํ", "๎"]
TRAILING = ["ะ", "า", "ำ", "ๅ", "ๆ", "ฯ"]
THAI_DIGITS = [chr(c) for c in range(0x0E50, 0x0E5A)]
NOISE = [" ", "  ", ".", ",", "-", "!", "?", "(", ")", "\"", "'", "/", "\t", "\n",
         "a", "Z", "x1", "0", "9", "๏", "๚", "๛", "\U0001F600", "\U0001F44D",
         "​", " ", "́", "中", "ລ", "ក", "\ud800", "\udc00", "￿"]


def syllable(rng):
    out = []
    if rng.random() < 0.3:
        out.append(rng.choice(LEADING))
    out.append(rng.choice(CONSONANTS))
    if rng.random() < 0.2:
        out.append(rng.choice(CONSONANTS))
    if rng.random() < 0.4:
        out.append(rng.choice(ABOVE_BELOW))
    if rng.random() < 0.4:
        out.append(rng.choice(TONES))
    if rng.random() < 0.3:
        out.append(rng.choice(TRAILING))
    if rng.random() < 0.4:
        out.append(rng.choice(CONSONANTS))
    return "".join(out)


def syllable_fuzz(seed, count, max_syllables=25):
    rng = random.Random(seed)
    out = []
    for _ in range(count):
        parts = []
        for _ in range(rng.randint(1, max_syllables)):
            roll = rng.random()
            if roll < 0.55:
                parts.append(syllable(rng))
            elif roll < 0.85:
                parts.append(rng.choice(WORDS))
            elif roll < 0.92:
                parts.append("".join(rng.choice(THAI_DIGITS) for _ in range(rng.randint(1, 4))))
            else:
                parts.append(rng.choice(NOISE))
        out.append("".join(parts))
    return out


def word_fuzz(seed, count, max_words=30):
    rng = random.Random(seed)
    out = []
    for _ in range(count):
        n = rng.randint(1, max_words)
        separator = rng.choice(["", "", "", " "])
        out.append(separator.join(rng.choice(WORDS) for _ in range(n)))
    return out


def paragraphs(seed, count):
    rng = random.Random(seed)
    out = []
    for _ in range(count):
        n = rng.randint(5, 60)
        out.append(rng.choice(["", " "]).join(rng.choice(SENTENCES) for _ in range(n)))
    return out


def thai_inputs():
    return (SENTENCES + CORPUS + word_fuzz(8101, 700) + syllable_fuzz(8102, 1200)
            + fuzz_inputs(8103, 150) + paragraphs(8104, 40)
            + ["ภาษาไทย" * 400, "ก" * 600, "ไทย" + "x" * 300, "ไทย" + "\U0001F600" * 50])


def family_thai():
    cases = []
    inputs = thai_inputs()
    cases.append(analyzer("thai-keyword", "keyword", filters=[("ThaiWord", {}, {})], inputs=inputs))
    cases.append(analyzer("thai-whitespace", "whitespace", filters=[("ThaiWord", {}, {})], inputs=inputs))
    cases.append(analyzer("thai-letter", "letter", filters=[("ThaiWord", {}, {})],
                          inputs=SENTENCES + word_fuzz(8201, 200) + syllable_fuzz(8202, 300)))
    small = SENTENCES + word_fuzz(8301, 80) + syllable_fuzz(8302, 120) + CORPUS[:30]
    for version in VERSIONS:
        props = {"luceneMatchVersion": version}
        cases.append(analyzer("thai-version-%s" % version, "whitespace", filters=[("ThaiWord", props, {})], inputs=small))
        cases.append(analyzer("thai-keyword-version-%s" % version, "keyword", filters=[("ThaiWord", props, {})],
                              inputs=SENTENCES + ["ABCไทย", "ภาษาไทยABC DEF", "ÀÉÎภาษาไทยÕÜ"]))
        # Holes left by the stop filter: the first word of a split token
        # keeps its increment, later ones get 1 (or, before 3.1, the
        # token's own).
        stop_props = {"words": "stop.txt", "luceneMatchVersion": version}
        cases.append(analyzer("thai-after-stop-%s" % version, "whitespace",
                              filters=[("Stop", stop_props, {"stop.txt": "the\nของ\nและ\n"}), ("ThaiWord", props, {})],
                              inputs=["the ภาษาไทยง่ายนิดเดียว", "the the ภาษาไทย และ ประเทศไทย the",
                                      "ของ กรุงเทพมหานคร the x ฉันกินข้าวแล้ว"] + small[:60]))
    cases.append(analyzer("thai-then-lowercase", "whitespace",
                          filters=[("ThaiWord", {}, {}), ("LowerCase", {}, {})],
                          inputs=["ภาษาไทยABC ABCภาษาไทย", "ÀÉภาษา"] + SENTENCES))
    cases.append(analyzer("thai-then-stop", "whitespace",
                          filters=[("ThaiWord", {}, {}), ("Stop", {"words": "s.txt"}, {"s.txt": "ภาษา\nง่าย\nที่\n"})],
                          inputs=SENTENCES))
    cases.append(analyzer("thai-twice", "whitespace",
                          filters=[("ThaiWord", {}, {}), ("ThaiWord", {}, {})], inputs=SENTENCES))
    cases.append(analyzer("thai-unknown-param", "whitespace", filters=[("ThaiWord", {"foo": "bar"}, {})], inputs=["ไทย"]))
    cases.append(analyzer("thai-bad-version", "whitespace",
                          filters=[("ThaiWord", {"luceneMatchVersion": "LUCENE_99"}, {})], inputs=["ไทย"]))
    return cases


FAMILIES = {"thai": family_thai}
