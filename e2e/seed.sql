INSERT INTO cards(user_id,kind,title,difficulty,recurrence,start_on,created_at,updated_at)
SELECT 1,'routine',value,2,'{"every":1,"unit":"day","weekdays":[]}', '2026-01-01','2026-01-01T10:00:00Z','2026-01-01T10:00:00Z' FROM json_each('["Water the herbs","Walk the dog","Tidy the kitchen"]');
INSERT INTO cards(user_id,kind,title,difficulty,daily_cap,created_at,updated_at)
VALUES(1,'habit','Drink water',1,8,'2026-01-01T10:00:00Z','2026-01-01T10:00:00Z'),
(1,'habit','Stretch',1,4,'2026-01-01T10:00:00Z','2026-01-01T10:00:00Z'),
(1,'task','Return library books',3,NULL,'2026-01-01T10:00:00Z','2026-01-01T10:00:00Z');
INSERT INTO lists(user_id,title,kind,created_at,updated_at)
SELECT 1,value,'shopping','2026-01-01T10:00:00Z','2026-01-01T10:00:00Z' FROM json_each('["Garden","Hardware","Farmers market"]');
INSERT INTO list_items(list_id,user_id,title,created_at,updated_at)
SELECT 3,1,value,'2026-01-01T10:00:00Z','2026-01-01T10:00:00Z' FROM json_each('["Peaches","Fresh basil","Sourdough","Cherry tomatoes","Olive oil"]');
