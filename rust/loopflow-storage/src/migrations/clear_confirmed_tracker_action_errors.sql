UPDATE tracker_actions SET error=NULL WHERE phase='confirmed' AND error IS NOT NULL;
