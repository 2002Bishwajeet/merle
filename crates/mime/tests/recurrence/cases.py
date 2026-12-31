"""Writes cases.tsv: what python-dateutil makes of recurrence rules, for tests/occurrences.rs.

    python3 crates/mime/tests/recurrence/cases.py > crates/mime/tests/recurrence/cases.tsv
"""

from datetime import datetime, timezone
from zoneinfo import ZoneInfo

from dateutil.rrule import rrulestr

# What it shows, the time zone, the first time, the rule, and the window.
CASES = [
    ("daily over the start of summer time", "Europe/Berlin", "20270326T090000", "FREQ=DAILY", "20270326", "20270331"),
    ("daily over its end", "Europe/Berlin", "20261001T090000", "FREQ=DAILY", "20261023", "20261028"),
    ("daily at a time the clocks skip", "America/New_York", "20270301T023000", "FREQ=DAILY", "20270312", "20270317"),
    ("daily at a time there is twice", "America/New_York", "20261020T013000", "FREQ=DAILY", "20261030", "20261104"),
    ("daily where summer is in January", "Australia/Lord_Howe", "20260301T080000", "FREQ=DAILY", "20260403", "20260407"),
    ("hourly over the skipped hour", "Europe/Paris", "20270327T220000", "FREQ=HOURLY", "20270328", "20270329"),
    ("every fifth day over a new year", "Asia/Kolkata", "20201003T183000", "FREQ=DAILY;INTERVAL=5", "20261220", "20270120"),
    ("last weekday of the month", "Europe/London", "20260130T170000", "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1", "20260101", "20270401"),
    ("last Friday of the month", "Europe/London", "20260130T170000", "FREQ=MONTHLY;BYDAY=-1FR", "20260601", "20270201"),
    ("last day of the month", "Asia/Tokyo", "20260131T100000", "FREQ=MONTHLY;BYMONTHDAY=-1", "20271101", "20280501"),
    ("the 31st", "Asia/Tokyo", "20260131T100000", "FREQ=MONTHLY", "20260101", "20270401"),
    ("second Tuesday of every third month", "America/Denver", "20260113T110000", "FREQ=MONTHLY;INTERVAL=3;BYDAY=2TU", "20260101", "20271231"),
    ("29 February", "Europe/Paris", "20240229T120000", "FREQ=YEARLY", "20240101", "20450101"),
    ("29 February by the rule, over 1900", "UTC", "18800229T120000", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29", "18900101", "19100101"),
    ("every second week, from Sunday", "Europe/Berlin", "20260104T100000", "FREQ=WEEKLY;INTERVAL=2;BYDAY=SU,TU;WKST=SU", "20270301", "20270501"),
    ("every second week, from Monday", "Europe/Berlin", "20260104T100000", "FREQ=WEEKLY;INTERVAL=2;BYDAY=SU,TU;WKST=MO", "20270301", "20270501"),
    ("weekly, counted from the first", "Europe/Berlin", "20260903T100000", "FREQ=WEEKLY;COUNT=20;BYDAY=TH,MO", "20261015", "20270301"),
    ("until a time in UTC", "America/Los_Angeles", "20260901T200000", "FREQ=DAILY;UNTIL=20260911T030000Z", "20260906", "20261001"),
    ("until just before a time in UTC", "America/Los_Angeles", "20260901T200000", "FREQ=DAILY;UNTIL=20260911T025959Z", "20260906", "20261001"),
    ("Thanksgiving", "America/New_York", "20201126T150000", "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH", "20200101", "20300101"),
    ("first day of week 53", "Europe/Berlin", "20201228T090000", "FREQ=YEARLY;BYWEEKNO=53;BYDAY=MO", "20200101", "20450101"),
    ("day 366", "Europe/Berlin", "20201231T090000", "FREQ=YEARLY;BYYEARDAY=366", "20200101", "20450101"),
    ("last but one day of the year", "Europe/Berlin", "20201230T090000", "FREQ=YEARLY;BYYEARDAY=-2", "20250101", "20290101"),
    ("three times a day", "Europe/Berlin", "20260101T080000", "FREQ=DAILY;BYHOUR=8,13,20;BYMINUTE=30", "20261024", "20261027"),
    ("last of the times of the month", "Europe/Berlin", "20260101T080000", "FREQ=MONTHLY;BYDAY=SA,SU;BYHOUR=9,18;BYSETPOS=-1", "20260201", "20260901"),
    ("every 45 minutes in the morning", "Europe/Berlin", "20260706T080000", "FREQ=MINUTELY;INTERVAL=45;BYHOUR=8,9,10", "20260708", "20260710"),
    ("weekdays by the hour", "Europe/Berlin", "20260706T080000", "FREQ=HOURLY;INTERVAL=5;BYDAY=MO,TU,WE,TH,FR", "20260710", "20260714"),
    ("January by the day", "UTC", "20200101T080000", "FREQ=DAILY;INTERVAL=10;BYMONTH=1", "20260101", "20280101"),
]


def aware(text, zone):
    form = "%Y%m%dT%H%M%S" if "T" in text else "%Y%m%d"
    return datetime.strptime(text, form).replace(tzinfo=zone)


def main():
    print("# Written by cases.py")
    for title, name, start, rule, begin, end in CASES:
        zone = ZoneInfo(name)
        begin, end = aware(begin, zone).astimezone(timezone.utc), aware(end, zone).astimezone(timezone.utc)
        times = {}
        for time in rrulestr(rule, dtstart=aware(start, zone)):
            # By UTC a time the clocks skip is the one they show instead, which another may have too.
            time = time.astimezone(timezone.utc)
            if time >= end:
                break
            if time >= begin:
                times[time] = time.astimezone(zone).isoformat(timespec="minutes")
        print(title, name, start, rule, *(f"{time:%Y-%m-%dT%H:%MZ}" for time in (begin, end)), " ".join(times.values()), sep="\t")


if __name__ == "__main__":
    main()
