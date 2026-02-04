#!/usr/bin/bash

MESSAGE="Hello, Object Storage!";

# Create a test file
echo $MESSAGE > test.txt

# Upload and extract ID (requires jq)
ID=$(curl -s -F "file=@test.txt" http://localhost:8080/objects | jq -r '.id')

# Download it back
DOWNLOADED=$(curl http://localhost:8080/objects/$ID)

if [ "$DOWNLOADED" == "$MESSAGE" ]
then
  echo PASS
  exit 0
else
  echo "FAILED ${DOWNLOADED} != ${MESSAGE}"
  exit 1
fi
